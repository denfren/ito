#![allow(clippy::disallowed_methods)]

use std::future::Future;

use mlua::{
    AnyUserData, FromLuaMulti, Function, IntoLuaMulti, Lua, MaybeSend, MultiValue,
    Result as LuaResult, UserDataMethods, UserDataRef, UserDataRefMut, Value, Variadic,
};

pub(crate) trait Arg {
    const VARIADIC: bool = false;
}

pub(crate) trait Arity {
    const MAX: Option<usize>;
}

impl Arity for () {
    const MAX: Option<usize> = Some(0);
}

impl<T: Arg> Arity for T {
    const MAX: Option<usize> = if T::VARIADIC { None } else { Some(1) };
}

macro_rules! arity_tuple {
    ($n:expr; $($t:ident),+) => {
        impl<$($t: Arg),+> Arity for ($($t,)+) {
            const MAX: Option<usize> = if false $(|| $t::VARIADIC)+ { None } else { Some($n) };
        }
    };
}
arity_tuple!(1; A);
arity_tuple!(2; A, B);
arity_tuple!(3; A, B, C);
arity_tuple!(4; A, B, C, D);
arity_tuple!(5; A, B, C, D, E);
arity_tuple!(6; A, B, C, D, E, F);
arity_tuple!(7; A, B, C, D, E, F, G);
arity_tuple!(8; A, B, C, D, E, F, G, H);

macro_rules! arg {
    ($($t:ty),* $(,)?) => { $(impl Arg for $t {})* };
}
arg!(
    Value,
    mlua::LuaString,
    mlua::Table,
    Function,
    AnyUserData,
    mlua::Thread,
    mlua::LightUserData,
    mlua::Buffer,
    String,
    bool,
    i8,
    i16,
    i32,
    i64,
    isize,
    u8,
    u16,
    u32,
    u64,
    usize,
    f32,
    f64,
    std::path::PathBuf,
);

impl<T> Arg for Option<T> {}
impl<T> Arg for Vec<T> {}
impl<K, V, S> Arg for std::collections::HashMap<K, V, S> {}
impl<K, V> Arg for std::collections::BTreeMap<K, V> {}
impl<L, R> Arg for mlua::Either<L, R> {}
impl<T> Arg for UserDataRef<T> {}
impl<T> Arg for UserDataRefMut<T> {}
impl<T> Arg for Variadic<T> {
    const VARIADIC: bool = true;
}
impl Arg for MultiValue {
    const VARIADIC: bool = true;
}

pub(crate) fn check(
    who: &str,
    max: Option<usize>,
    args: &MultiValue,
    skip: usize,
) -> LuaResult<()> {
    let Some(max) = max else { return Ok(()) };
    let Some(extra) = args.iter().skip(skip + max).position(|v| !v.is_nil()) else {
        return Ok(());
    };
    let takes = match max {
        0 => "takes no arguments".to_string(),
        n => format!("takes at most {n}"),
    };
    Err(mlua::Error::runtime(format!(
        "{who}: unexpected argument #{} ({takes})",
        max + extra + 1
    )))
}

fn convert<A: FromLuaMulti + Arity>(
    lua: &Lua,
    who: &str,
    args: MultiValue,
    skip: usize,
    first: usize,
    to: Option<&str>,
) -> LuaResult<A> {
    check(who, A::MAX.map(|m| m.saturating_sub(skip)), &args, skip)?;
    A::from_lua_args(args, first, to, lua)
}

pub(crate) trait LuaExt {
    fn function<A, R, F>(&self, who: impl Into<String>, f: F) -> LuaResult<Function>
    where
        A: FromLuaMulti + Arity,
        R: IntoLuaMulti,
        F: Fn(&Lua, A) -> LuaResult<R> + MaybeSend + 'static;

    fn async_function<A, R, F, FR>(&self, who: impl Into<String>, f: F) -> LuaResult<Function>
    where
        A: FromLuaMulti + Arity,
        R: IntoLuaMulti,
        F: Fn(Lua, A) -> FR + MaybeSend + 'static,
        FR: Future<Output = LuaResult<R>> + MaybeSend + 'static;
}

impl LuaExt for Lua {
    fn function<A, R, F>(&self, who: impl Into<String>, f: F) -> LuaResult<Function>
    where
        A: FromLuaMulti + Arity,
        R: IntoLuaMulti,
        F: Fn(&Lua, A) -> LuaResult<R> + MaybeSend + 'static,
    {
        let who = who.into();
        self.create_function(move |lua, args: MultiValue| {
            f(lua, convert(lua, &who, args, 0, 1, None)?)
        })
    }

    fn async_function<A, R, F, FR>(&self, who: impl Into<String>, f: F) -> LuaResult<Function>
    where
        A: FromLuaMulti + Arity,
        R: IntoLuaMulti,
        F: Fn(Lua, A) -> FR + MaybeSend + 'static,
        FR: Future<Output = LuaResult<R>> + MaybeSend + 'static,
    {
        let who = who.into();
        self.create_async_function(move |lua, args: MultiValue| {
            let fut = convert(&lua, &who, args, 0, 1, None).map(|a| f(lua, a));
            async move { fut?.await }
        })
    }
}

pub(crate) struct Methods<'a, M> {
    inner: &'a mut M,
    recv: &'static str,
}

impl<'a, M> Methods<'a, M> {
    pub(crate) fn new(inner: &'a mut M, recv: &'static str) -> Self {
        Methods { inner, recv }
    }

    fn who(&self, name: &str) -> String {
        format!("{}:{name}", self.recv)
    }

    pub(crate) fn add_method<T, F, A, R>(&mut self, name: impl Into<String>, f: F)
    where
        M: UserDataMethods<T>,
        F: Fn(&Lua, &T, A) -> LuaResult<R> + MaybeSend + 'static,
        A: FromLuaMulti + Arity,
        R: IntoLuaMulti,
    {
        let name = name.into();
        let who = self.who(&name);
        let to = name.clone();
        self.inner
            .add_method(name, move |lua, this, args: MultiValue| {
                f(lua, this, convert(lua, &who, args, 0, 2, Some(&to))?)
            });
    }

    pub(crate) fn add_async_method<T, F, A, FR, R>(&mut self, name: impl Into<String>, f: F)
    where
        T: 'static,
        M: UserDataMethods<T>,
        F: Fn(Lua, UserDataRef<T>, A) -> FR + MaybeSend + 'static,
        A: FromLuaMulti + Arity,
        FR: Future<Output = LuaResult<R>> + MaybeSend + 'static,
        R: IntoLuaMulti,
    {
        let name = name.into();
        let who = self.who(&name);
        let to = name.clone();
        self.inner
            .add_async_method(name, move |lua, this, args: MultiValue| {
                let fut = convert(&lua, &who, args, 0, 2, Some(&to)).map(|a| f(lua, this, a));
                async move { fut?.await }
            });
    }

    pub(crate) fn add_function<T, F, A, R>(&mut self, name: impl Into<String>, f: F)
    where
        M: UserDataMethods<T>,
        F: Fn(&Lua, A) -> LuaResult<R> + MaybeSend + 'static,
        A: FromLuaMulti + Arity,
        R: IntoLuaMulti,
    {
        let name = name.into();
        let who = self.who(&name);
        let to = name.clone();
        self.inner.add_function(name, move |lua, args: MultiValue| {
            f(lua, convert(lua, &who, args, 1, 1, Some(&to))?)
        });
    }

    pub(crate) fn add_async_function<T, F, A, FR, R>(&mut self, name: impl Into<String>, f: F)
    where
        M: UserDataMethods<T>,
        F: Fn(Lua, A) -> FR + MaybeSend + 'static,
        A: FromLuaMulti + Arity,
        FR: Future<Output = LuaResult<R>> + MaybeSend + 'static,
        R: IntoLuaMulti,
    {
        let name = name.into();
        let who = self.who(&name);
        let to = name.clone();
        self.inner
            .add_async_function(name, move |lua, args: MultiValue| {
                let fut = convert(&lua, &who, args, 1, 1, Some(&to)).map(|a| f(lua, a));
                async move { fut?.await }
            });
    }

    pub(crate) fn add_meta_method<T, F, A, R>(&mut self, name: impl Into<String>, f: F)
    where
        M: UserDataMethods<T>,
        F: Fn(&Lua, &T, A) -> LuaResult<R> + MaybeSend + 'static,
        A: FromLuaMulti + Arity,
        R: IntoLuaMulti,
    {
        let name = name.into();
        if name != mlua::MetaMethod::Call.name() {
            self.inner.add_meta_method(name, f);
            return;
        }
        let who = format!("{}(...)", self.recv);
        let to = name.clone();
        self.inner
            .add_meta_method(name, move |lua, this, args: MultiValue| {
                f(lua, this, convert(lua, &who, args, 0, 2, Some(&to))?)
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::{UserData, Variadic};

    fn lua() -> Lua {
        let lua = Lua::new();
        let g = lua.globals();
        g.set("none", lua.function("t.none", |_, ()| Ok(0)).unwrap())
            .unwrap();
        g.set("one", lua.function("t.one", |_, a: i64| Ok(a)).unwrap())
            .unwrap();
        g.set(
            "two",
            lua.function("t.two", |_, (a, b): (i64, i64)| Ok(a + b))
                .unwrap(),
        )
        .unwrap();
        g.set(
            "opt",
            lua.function("t.opt", |_, (a, b): (i64, Option<i64>)| {
                Ok(a + b.unwrap_or(0))
            })
            .unwrap(),
        )
        .unwrap();
        g.set(
            "var",
            lua.function("t.var", |_, args: Variadic<Value>| Ok(args.len()))
                .unwrap(),
        )
        .unwrap();
        g.set(
            "headvar",
            lua.function("t.headvar", |_, (_a, rest): (i64, Variadic<Value>)| {
                Ok(rest.len())
            })
            .unwrap(),
        )
        .unwrap();
        g.set(
            "multi",
            lua.function("t.multi", |_, args: MultiValue| Ok(args.len()))
                .unwrap(),
        )
        .unwrap();
        g.set(
            "later",
            lua.async_function("t.later", |_, (a, b): (i64, Option<i64>)| async move {
                Ok(a + b.unwrap_or(0))
            })
            .unwrap(),
        )
        .unwrap();
        g.set("c", Counter(5)).unwrap();
        lua
    }

    struct Counter(i64);

    impl UserData for Counter {
        fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
            let methods = &mut Methods::new(methods, "c");
            methods.add_method("get", |_, this, ()| Ok(this.0));
            methods.add_method("add", |_, this, n: i64| Ok(this.0 + n));
            methods.add_async_method("wait", |_, this, n: Option<i64>| async move {
                Ok(this.0 + n.unwrap_or(0))
            });
            methods.add_function("pick", |_, (_ud, n): (AnyUserData, i64)| Ok(n));
            methods.add_async_function(
                "later",
                |_, (_ud, n): (AnyUserData, i64)| async move { Ok(n) },
            );
            methods.add_meta_method(mlua::MetaMethod::ToString, |_, this, ()| {
                Ok(format!("counter {}", this.0))
            });
            methods.add_meta_method(mlua::MetaMethod::Call, |_, this, n: i64| Ok(this.0 * n));
        }
    }

    fn run(src: &str) -> Result<Value, String> {
        let lua = lua();
        futures_lite_block_on(lua.load(src).eval_async::<Value>()).map_err(|e| e.to_string())
    }

    fn futures_lite_block_on<F: Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    fn ok(src: &str) -> i64 {
        match run(src) {
            Ok(Value::Integer(n)) => n,
            other => panic!("{src}: {other:?}"),
        }
    }

    fn err(src: &str, msg: &str) {
        match run(src) {
            Err(e) => assert!(e.contains(msg), "{src}: {e}"),
            Ok(v) => panic!("{src}: expected an error, got {v:?}"),
        }
    }

    #[test]
    fn exact_arity_is_accepted() {
        assert_eq!(ok("return none()"), 0);
        assert_eq!(ok("return one(1)"), 1);
        assert_eq!(ok("return two(1, 2)"), 3);
        assert_eq!(ok("return opt(1, 2)"), 3);
    }

    #[test]
    fn omitted_optional_is_accepted() {
        assert_eq!(ok("return opt(1)"), 1);
        assert_eq!(ok("return later(4)"), 4);
    }

    #[test]
    fn extra_non_nil_argument_raises() {
        err(
            "return none(1)",
            "t.none: unexpected argument #1 (takes no arguments)",
        );
        err(
            "return one(1, 2)",
            "t.one: unexpected argument #2 (takes at most 1)",
        );
        err(
            "return two(0, 10, 'foo')",
            "t.two: unexpected argument #3 (takes at most 2)",
        );
        err(
            "return opt(1, 2, 3)",
            "t.opt: unexpected argument #3 (takes at most 2)",
        );
    }

    #[test]
    fn trailing_nil_is_not_an_argument() {
        assert_eq!(ok("return two(0, 10, nil)"), 10);
        assert_eq!(ok("return two(0, 10, nil, nil)"), 10);
        assert_eq!(ok("return none(nil)"), 0);
        assert_eq!(ok("return opt(1, nil, nil)"), 1);
    }

    #[test]
    fn nil_gap_then_value_names_the_value() {
        err(
            "return two(0, 10, nil, 'x')",
            "t.two: unexpected argument #4 (takes at most 2)",
        );
    }

    #[test]
    fn variadic_is_unlimited() {
        assert_eq!(ok("return var(1, 2, 3, 4, 5)"), 5);
        assert_eq!(ok("return headvar(1, 2, 3, 4, 5)"), 4);
        assert_eq!(ok("return multi(1, 2, 3)"), 3);
    }

    #[test]
    fn async_function_is_checked() {
        err(
            "return later(1, 2, 3)",
            "t.later: unexpected argument #3 (takes at most 2)",
        );
    }

    #[test]
    fn methods_do_not_count_self() {
        assert_eq!(ok("return c:get()"), 5);
        assert_eq!(ok("return c:add(1)"), 6);
        assert_eq!(ok("return c:add(1, nil)"), 6);
        err(
            "return c:get(1)",
            "c:get: unexpected argument #1 (takes no arguments)",
        );
        err(
            "return c:add(1, 2)",
            "c:add: unexpected argument #2 (takes at most 1)",
        );
        assert_eq!(ok("return c:pick(7)"), 7);
        err(
            "return c:pick(7, 8)",
            "c:pick: unexpected argument #2 (takes at most 1)",
        );
    }

    #[test]
    fn async_methods_are_checked() {
        assert_eq!(ok("return c:wait()"), 5);
        assert_eq!(ok("return c:wait(1)"), 6);
        err(
            "return c:wait(1, 2)",
            "c:wait: unexpected argument #2 (takes at most 1)",
        );
        assert_eq!(ok("return c:later(3)"), 3);
        err(
            "return c:later(3, 4)",
            "c:later: unexpected argument #2 (takes at most 1)",
        );
    }

    #[test]
    fn metamethods_follow_lua() {
        let lua = lua();
        let s: String = lua.load("return tostring(c)").eval().unwrap();
        assert_eq!(s, "counter 5");
        assert_eq!(ok("return c(2)"), 10);
        err(
            "return c(2, 3)",
            "c(...): unexpected argument #2 (takes at most 1)",
        );
    }

    #[test]
    fn type_errors_still_read_as_mlua_s() {
        err("return two(1, 'x')", "bad argument #2");
    }
}
