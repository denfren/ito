use crate::scripting::args::LuaExt;
use crate::scripting::encoding::{hex_decode, hex_encode};
use aes::Aes256;
use ctr::cipher::{KeyIvInit, StreamCipher};
use hmac::{Hmac, KeyInit, Mac};
use mlua::{Lua, LuaString, Result as LuaResult, Table};
use pbkdf2::pbkdf2_hmac;
use rand::Rng;
use sha2::Sha256;

const HEADER: &str = "$ANSIBLE_VAULT;1.1;AES256";
const HEADER_12: &str = "$ANSIBLE_VAULT;1.2;AES256";
const PBKDF2_ROUNDS: u32 = 10_000;
const SALT_LEN: usize = 32;
const KEY_LEN: usize = 32;
const IV_LEN: usize = 16;
const BLOCK: usize = 16;
const WRAP_WIDTH: usize = 80;

type Aes256Ctr = ctr::Ctr128BE<Aes256>;
type HmacSha256 = Hmac<Sha256>;

fn derive_keys(password: &[u8], salt: &[u8]) -> ([u8; KEY_LEN], [u8; KEY_LEN], [u8; IV_LEN]) {
    let mut out = [0u8; 2 * KEY_LEN + IV_LEN];
    pbkdf2_hmac::<Sha256>(password, salt, PBKDF2_ROUNDS, &mut out);
    let mut key = [0u8; KEY_LEN];
    let mut hmac_key = [0u8; KEY_LEN];
    let mut iv = [0u8; IV_LEN];
    key.copy_from_slice(&out[..KEY_LEN]);
    hmac_key.copy_from_slice(&out[KEY_LEN..2 * KEY_LEN]);
    iv.copy_from_slice(&out[2 * KEY_LEN..]);
    (key, hmac_key, iv)
}

fn pkcs7_pad(data: &[u8]) -> Vec<u8> {
    let pad_len = BLOCK - (data.len() % BLOCK);
    let mut out = Vec::with_capacity(data.len() + pad_len);
    out.extend_from_slice(data);
    out.extend(std::iter::repeat_n(pad_len as u8, pad_len));
    out
}

fn pkcs7_unpad(data: &[u8]) -> LuaResult<&[u8]> {
    let bad = || mlua::Error::runtime("ansible.vault: invalid padding (wrong key?)");
    let &pad_len = data.last().ok_or_else(bad)?;
    let pad_len = pad_len as usize;
    if pad_len == 0 || pad_len > BLOCK || pad_len > data.len() {
        return Err(bad());
    }
    let (rest, padding) = data.split_at(data.len() - pad_len);
    if padding.iter().any(|&b| b as usize != pad_len) {
        return Err(bad());
    }
    Ok(rest)
}

fn encrypt(plaintext: &[u8], password: &[u8]) -> String {
    let mut salt = [0u8; SALT_LEN];
    rand::rng().fill_bytes(&mut salt);
    let (key, hmac_key, iv) = derive_keys(password, &salt);

    let mut ciphertext = pkcs7_pad(plaintext);
    Aes256Ctr::new(&key.into(), &iv.into()).apply_keystream(&mut ciphertext);

    let mut mac = HmacSha256::new_from_slice(&hmac_key).expect("HMAC accepts any key length");
    mac.update(&ciphertext);
    let tag = mac.finalize().into_bytes();

    let body = format!(
        "{}\n{}\n{}",
        hex_encode(salt),
        hex_encode(tag),
        hex_encode(ciphertext)
    );
    hex_encode(body)
}

fn decrypt(payload: &str, password: &[u8]) -> LuaResult<Vec<u8>> {
    let bad_format = || mlua::Error::runtime("ansible.vault: malformed vault payload");
    let body = hex_decode(payload.trim()).ok_or_else(bad_format)?;
    let body = String::from_utf8(body).map_err(|_| bad_format())?;

    let mut lines = body.lines();
    let salt = hex_decode(lines.next().ok_or_else(bad_format)?).ok_or_else(bad_format)?;
    let tag = hex_decode(lines.next().ok_or_else(bad_format)?).ok_or_else(bad_format)?;
    let mut ciphertext = hex_decode(lines.next().ok_or_else(bad_format)?).ok_or_else(bad_format)?;

    let (key, hmac_key, iv) = derive_keys(password, &salt);

    let mut mac = HmacSha256::new_from_slice(&hmac_key).expect("HMAC accepts any key length");
    mac.update(&ciphertext);
    mac.verify_slice(&tag).map_err(|_| {
        mlua::Error::runtime("ansible.vault: HMAC verification failed (wrong key?)")
    })?;

    Aes256Ctr::new(&key.into(), &iv.into()).apply_keystream(&mut ciphertext);
    Ok(pkcs7_unpad(&ciphertext)?.to_vec())
}

fn format_vault(payload: &str) -> String {
    let mut out = String::from(HEADER);
    out.push('\n');
    for chunk in payload.as_bytes().chunks(WRAP_WIDTH) {
        out.push_str(std::str::from_utf8(chunk).expect("hex is ASCII"));
        out.push('\n');
    }
    out
}

fn is_vault_header(header: &str) -> bool {
    let header = header.trim();
    header == HEADER
        || header
            .strip_prefix(HEADER_12)
            .is_some_and(|rest| rest.starts_with(';') && rest.len() > 1)
}

fn strip_vault(text: &str) -> LuaResult<String> {
    let mut lines = text.lines();
    let header = lines
        .next()
        .filter(|h| !h.trim().is_empty())
        .ok_or_else(|| mlua::Error::runtime("ansible.vault: empty input"))?;
    if !is_vault_header(header) {
        return Err(mlua::Error::runtime(format!(
            "ansible.vault: not a vault (expected '{HEADER}' or '{HEADER_12};<label>' header)"
        )));
    }
    Ok(lines.map(str::trim).collect::<Vec<_>>().join(""))
}

fn check_password(password: &[u8]) -> LuaResult<()> {
    if password.is_empty() {
        return Err(mlua::Error::runtime("ansible.vault: empty password"));
    }
    Ok(())
}

#[cfg(unix)]
fn is_executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &std::fs::Metadata) -> bool {
    false
}

fn strip_whitespace(s: &[u8]) -> &[u8] {
    let start = s.iter().position(|b| !b.is_ascii_whitespace());
    let Some(start) = start else { return &[] };
    let end = s.iter().rposition(|b| !b.is_ascii_whitespace()).unwrap();
    &s[start..=end]
}

async fn load_password_file(path: &std::path::Path) -> LuaResult<Vec<u8>> {
    let fail =
        |what: String| mlua::Error::runtime(format!("ansible.vault.load_password_file: {what}"));
    let path = std::path::absolute(path).map_err(|e| fail(format!("{}: {e}", path.display())))?;
    let path = path.as_path();
    let metadata = tokio::fs::metadata(path)
        .await
        .map_err(|e| fail(format!("{}: {e}", path.display())))?;

    let raw = if is_executable(&metadata) {
        let output = tokio::process::Command::new(path)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::inherit())
            .output()
            .await
            .map_err(|e| fail(format!("running '{}': {e}", path.display())))?;
        if !output.status.success() {
            return Err(fail(format!(
                "'{}' exited with {}",
                path.display(),
                output.status
            )));
        }
        output.stdout
    } else {
        tokio::fs::read(path)
            .await
            .map_err(|e| fail(format!("{}: {e}", path.display())))?
    };

    let password = strip_whitespace(&raw).to_vec();
    if password.is_empty() {
        return Err(fail(format!(
            "'{}' yielded an empty password",
            path.display()
        )));
    }
    Ok(password)
}

pub fn register(lua: &Lua) -> LuaResult<()> {
    let vault = lua.create_table()?;

    vault.raw_set(
        "decrypt",
        lua.function(
            "ansible.vault.decrypt",
            |lua, (vault_text, password): (LuaString, LuaString)| {
                check_password(&password.as_bytes())?;
                let text = std::str::from_utf8(&vault_text.as_bytes())
                    .map_err(|_| mlua::Error::runtime("ansible.vault: input is not valid UTF-8"))?
                    .to_owned();
                let payload = strip_vault(&text)?;
                let plain = decrypt(&payload, &password.as_bytes())?;
                lua.create_string(plain)
            },
        )?,
    )?;

    vault.raw_set(
        "is_vault",
        lua.function("ansible.vault.is_vault", |_, text: LuaString| {
            let bytes = text.as_bytes();
            let first = bytes.split(|&b| b == b'\n').next().unwrap_or_default();
            Ok(std::str::from_utf8(first).is_ok_and(is_vault_header))
        })?,
    )?;

    let exports = lua.create_table()?;
    exports.raw_set("vault", vault)?;
    lua.globals().raw_set("ansible", exports)?;
    Ok(())
}

pub fn register_host(lua: &Lua) -> LuaResult<()> {
    let exports: Table = lua.globals().get("ansible")?;
    let vault: Table = exports.get("vault")?;
    vault.raw_set(
        "encrypt",
        lua.function(
            "ansible.vault.encrypt",
            |_, (plain, password): (LuaString, LuaString)| {
                check_password(&password.as_bytes())?;
                let payload = encrypt(&plain.as_bytes(), &password.as_bytes());
                Ok(format_vault(&payload))
            },
        )?,
    )?;
    vault.raw_set(
        "load_password_file",
        lua.async_function(
            "ansible.vault.load_password_file",
            |lua, path: String| async move {
                let bytes = load_password_file(std::path::Path::new(&path)).await?;
                lua.create_string(bytes)
            },
        )?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(script: &str) -> LuaResult<()> {
        let lua = Lua::new();
        register(&lua)?;
        register_host(&lua)?;
        lua.load(script).exec()
    }

    const LIPSUM_VAULT: &str = "$ANSIBLE_VAULT;1.1;AES256\n\
      34363666386533643832343235623034623131343631376365363864323931303064316139626539\n\
      6266306430383133643966343763613937626566646238650a616232363462343162346331393837\n\
      62643765353239396461636166616132353233313565653530366132643864643833363733343835\n\
      3133613135636532390a656665393735303966633239663762663061383632313330343338623361\n\
      32356566633836633132636233616463363862653832616535643530323362613937643638386539\n\
      39306565633761323364623061656138303866653164303362396233386561306566353434396465\n\
      36653438653863613763333438633065373364653463313436653737333663353139623136656235\n\
      30363330313132316666383435656635333830353535643434326463323032626231363365346565\n\
      61386338643530303139613337653439636337306533303332356431383066396566306562393739\n\
      34343866303633343832643338313863663832643833386231656132393664616635363333303065\n\
      39303238353435643136633564376333656462356334396564663862373261616237666461663562\n\
      36626434646635343939623436626132316564393166343330306335366131386661313261656338\n\
      66366335633238613737393265643539336239623964616231393761373738366530353861633637\n\
      66333632373636626365653636336630393230636561663632303234663632646262316636366135\n\
      31383334646138666664346262636337353632633337336633363564373230303134313764343265\n\
      37303936646436323332343237643466613461326431336665313731636466363436643530306163\n\
      32363137656231356236316330663733623239353161346233653630396636346566323535333864\n\
      65663165373964633863643966623333656238666461326362373239623966376434636539663431\n\
      35396430393464383436633932336537363330646634303733303935623335616366353636316236\n\
      65353036313930393831633862346434333038633034353138656537666532626336616439316338\n\
      35353666646134383163323731393733343738333865663934356330373936653139343863666335\n\
      36626166653632633266336235643532613532323630666131636538326166323431386166643861\n\
      36386335633132306662663466333861393062353766653961326332313732333065313931656261\n\
      65366464653863646634303037343835383936323431663261623230626466356233393335323264\n\
      63353061643065346434336338326365363365373864303964313964613663626262623730663632\n\
      6137643639343664346264353365353764646434323932316233\n";

    const LIPSUM_PLAIN: &str = "Lorem ipsum dolor sit amet, consectetur adipiscing elit. Proin ornare ullamcorper odio a lacinia. Duis eget placerat nunc. Cras vel sollicitudin sapien. Donec ac elit in felis pulvinar posuere. Sed laoreet sagittis nunc et commodo. Nulla posuere euismod enim nec ornare. Aliquam sed metus sed mauris eleifend sollicitudin. Praesent et eros elit. Suspendisse blandit sagittis mi, id efficitur tellus. Nunc at aliquam metus, ut euismod risus.\n";

    #[test]
    fn decrypts_a_vault_from_an_independent_implementation() {
        let lua = Lua::new();
        register(&lua).unwrap();
        register_host(&lua).unwrap();
        lua.globals().set("vault_text", LIPSUM_VAULT).unwrap();
        lua.globals().set("expected", LIPSUM_PLAIN).unwrap();
        lua.load(
            r#"
            local plain = ansible.vault.decrypt(vault_text, "shibboleet")
            assert(plain == expected, "decrypted: " .. plain)
        "#,
        )
        .exec()
        .unwrap();
    }

    #[test]
    fn wrong_password_raises() {
        let lua = Lua::new();
        register(&lua).unwrap();
        register_host(&lua).unwrap();
        lua.globals().set("vault_text", LIPSUM_VAULT).unwrap();
        let err = lua
            .load(r#"ansible.vault.decrypt(vault_text, "wrong")"#)
            .exec()
            .unwrap_err();
        assert!(
            err.to_string().contains("HMAC verification failed"),
            "got: {err}"
        );
    }

    #[test]
    fn round_trips_through_our_own_encrypt() {
        eval(
            r#"
            local plain = "hello, ansible\n"
            local encrypted = ansible.vault.encrypt(plain, "s3cr3t")
            assert(encrypted:match("^%$ANSIBLE_VAULT;1%.1;AES256\n"), "missing header")
            local decrypted = ansible.vault.decrypt(encrypted, "s3cr3t")
            assert(decrypted == plain, "decrypted: " .. decrypted)
        "#,
        )
        .unwrap();
    }

    #[test]
    fn wraps_body_at_eighty_columns() {
        eval(
            r#"
            local encrypted = ansible.vault.encrypt(string.rep("x", 500), "k")
            local lines = {}
            for line in encrypted:gmatch("[^\n]+") do
                table.insert(lines, line)
            end
            -- first line is the header, every other line but the last is 80 chars
            for i = 2, #lines - 1 do
                assert(#lines[i] == 80, "line " .. i .. " has length " .. #lines[i])
            end
        "#,
        )
        .unwrap();
    }

    #[test]
    fn not_a_vault_raises() {
        let err = eval(r#"ansible.vault.decrypt("not a vault", "k")"#).unwrap_err();
        assert!(err.to_string().contains("not a vault"), "got: {err}");
    }

    #[test]
    fn empty_plaintext_round_trips() {
        eval(
            r#"
            local encrypted = ansible.vault.encrypt("", "k")
            local decrypted = ansible.vault.decrypt(encrypted, "k")
            assert(decrypted == "", "expected empty string, got: '" .. decrypted .. "'")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn non_utf8_plaintext_round_trips() {
        eval(
            r#"
            local raw = string.char(255, 254, 0, 1, 200)
            local encrypted = ansible.vault.encrypt(raw, "k")
            local decrypted = ansible.vault.decrypt(encrypted, "k")
            assert(decrypted == raw, "binary payload did not round-trip")
        "#,
        )
        .unwrap();
    }

    fn eval_async(script: &str) -> LuaResult<()> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build test runtime");
        let local = tokio::task::LocalSet::new();
        local.block_on(&runtime, async {
            let lua = Lua::new();
            register(&lua)?;
            register_host(&lua)?;
            lua.load(script).exec_async().await
        })
    }

    #[test]
    fn password_file_reads_a_plain_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pw.txt");
        std::fs::write(&path, "hunter2\n").unwrap();
        let script = format!(
            r#"
            local pw = ansible.vault.load_password_file("{path}")
            assert(pw == "hunter2", "got: '" .. pw .. "'")
        "#,
            path = path.display()
        );
        eval_async(&script).unwrap();
    }

    #[test]
    fn password_file_without_trailing_newline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pw.txt");
        std::fs::write(&path, "hunter2").unwrap();
        let script = format!(
            r#"
            local pw = ansible.vault.load_password_file("{path}")
            assert(pw == "hunter2", "got: '" .. pw .. "'")
        "#,
            path = path.display()
        );
        eval_async(&script).unwrap();
    }

    #[test]
    fn password_file_strips_surrounding_whitespace() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pw.txt");
        std::fs::write(&path, "  \n\thunter2\r\n \n").unwrap();
        let script = format!(
            r#"
            local pw = ansible.vault.load_password_file("{path}")
            assert(pw == "hunter2", "got: '" .. pw .. "'")
        "#,
            path = path.display()
        );
        eval_async(&script).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn password_file_executes_when_executable() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pw.sh");
        std::fs::write(&path, "#!/bin/sh\necho hunter2\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let script = format!(
            r#"
            local pw = ansible.vault.load_password_file("{path}")
            assert(pw == "hunter2", "got: '" .. pw .. "'")
        "#,
            path = path.display()
        );
        eval_async(&script).unwrap();
    }

    #[test]
    fn password_file_missing_raises() {
        let err =
            eval_async(r#"ansible.vault.load_password_file("/no/such/file-xyz")"#).unwrap_err();
        assert!(err.to_string().contains("load_password_file"), "got: {err}");
    }

    #[test]
    #[cfg(unix)]
    fn password_file_nonzero_exit_raises() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pw.sh");
        std::fs::write(&path, "#!/bin/sh\necho oops\nexit 1\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let script = format!(
            r#"ansible.vault.load_password_file("{path}")"#,
            path = path.display()
        );
        let err = eval_async(&script).unwrap_err();
        assert!(err.to_string().contains("exited with"), "got: {err}");
    }

    #[test]
    fn decrypts_a_vault_produced_by_the_real_cli() {
        let dir = tempfile::tempdir().unwrap();
        let password_file = dir.path().join("testvault");
        std::fs::write(&password_file, "abcdef").unwrap();
        const FOO_VAULT: &str = "$ANSIBLE_VAULT;1.1;AES256\n\
          64626462303232656134643238393034326662343931323138373766643763383766363835646435\n\
          3133393134623639316238303664666263653638666364640a376536633165303363633238323935\n\
          34316338333963666663376466333734656464316634386361303664343233343938333234323137\n\
          6130643531306136660a373739326439363261613434363863663535646464616531366665373462\n\
          3737\n";
        let script = format!(
            r#"
            local pw = ansible.vault.load_password_file("{path}")
            local plain = ansible.vault.decrypt([[{vault}]], pw)
            assert(plain == "FOO", "decrypted: '" .. plain .. "'")
        "#,
            path = password_file.display(),
            vault = FOO_VAULT,
        );
        eval_async(&script).unwrap();
    }

    #[test]
    fn password_file_result_decrypts_a_vault() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pw.txt");
        std::fs::write(&path, "shibboleet\n").unwrap();
        let script = format!(
            r#"
            local pw = ansible.vault.load_password_file("{path}")
            local plain = ansible.vault.decrypt([[{vault}]], pw)
            assert(plain == [[{expected}]], "decrypted: " .. plain)
        "#,
            path = path.display(),
            vault = LIPSUM_VAULT,
            expected = LIPSUM_PLAIN,
        );
        eval_async(&script).unwrap();
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;

    fn eval(script: &str) -> LuaResult<()> {
        let lua = Lua::new();
        register(&lua)?;
        register_host(&lua)?;
        lua.load(script).exec()
    }

    #[test]
    fn empty_password_raises() {
        let err = eval(r#"ansible.vault.encrypt("x", "")"#).unwrap_err();
        assert!(err.to_string().contains("empty password"), "{err}");
        let err =
            eval(r#"ansible.vault.decrypt("$ANSIBLE_VAULT;1.1;AES256\n00", "")"#).unwrap_err();
        assert!(err.to_string().contains("empty password"), "{err}");
    }

    #[test]
    fn encrypt_is_host_only() {
        let lua = Lua::new();
        register(&lua).unwrap();
        lua.load("assert(ansible.vault.encrypt == nil and ansible.vault.decrypt ~= nil)")
            .exec()
            .unwrap();
    }

    #[test]
    fn is_vault_sniffs_the_header() {
        eval(
            r#"
            assert(ansible.vault.is_vault("$ANSIBLE_VAULT;1.1;AES256\nabc"))
            assert(ansible.vault.is_vault("$ANSIBLE_VAULT;1.2;AES256;prod\nabc"))
            assert(not ansible.vault.is_vault("$ANSIBLE_VAULT;1.2;AES256\nabc"))
            assert(not ansible.vault.is_vault("hello"))
        "#,
        )
        .unwrap();
    }

    #[test]
    fn reads_a_1_2_header_and_indented_body() {
        eval(
            r#"
            local v = ansible.vault.encrypt("secret", "pw")
            local lines = {}
            for l in v:gmatch("[^\n]+") do table.insert(lines, l) end
            lines[1] = "$ANSIBLE_VAULT;1.2;AES256;label"
            for i = 2, #lines do lines[i] = "    " .. lines[i] end
            assert(ansible.vault.decrypt(table.concat(lines, "\n") .. "\n\n", "pw") == "secret")
        "#,
        )
        .unwrap();
    }

    #[test]
    fn tampered_ciphertext_and_malformed_payload_raise() {
        let err = eval(
            r#"
            local v = ansible.vault.encrypt("secret", "pw")
            -- flip the last hex digit of the body
            local last = v:sub(-2, -2)
            v = v:sub(1, -3) .. (last == "0" and "1" or "0") .. "\n"
            ansible.vault.decrypt(v, "pw")
        "#,
        )
        .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("HMAC") || msg.contains("malformed"), "{msg}");
        let err =
            eval(r#"ansible.vault.decrypt("$ANSIBLE_VAULT;1.1;AES256\nzz", "pw")"#).unwrap_err();
        assert!(err.to_string().contains("malformed"), "{err}");
        let err = eval(r#"ansible.vault.decrypt("", "pw")"#).unwrap_err();
        assert!(err.to_string().contains("empty input"), "{err}");
    }
}
