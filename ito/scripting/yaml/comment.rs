use mlua::{AnyUserData, Lua, Value as LuaValue};
use yamlito::ast;
use yamlito::edit;

use super::edit::{Core, Path, path_arg, path_err};
use crate::scripting::fmtpath::Ctx;
use crate::scripting::trivia::{CommentSlot, Gap, TriviaCore};
use crate::scripting::views::ViewCore;

impl TriviaCore for Core {
    type Path = Path;
    const GAPS: &'static [Gap] = &Gap::ALL;
    const SLOTS: &'static [CommentSlot] = &CommentSlot::ALL;

    fn read_path(
        lua: &Lua,
        ud: &AnyUserData,
        method: &str,
        v: &LuaValue,
    ) -> mlua::Result<Option<Path>> {
        path_arg(lua, ud, method, v).map(Some)
    }

    fn write_path(lua: &Lua, ud: &AnyUserData, method: &str, v: &LuaValue) -> mlua::Result<Path> {
        path_arg(lua, ud, method, v)
    }

    fn gap(&self, path: &Path, gap: Gap) -> mlua::Result<Option<Vec<String>>> {
        let segs = path.segs();
        let read = match gap {
            Gap::Before => ast::trivia_before(&self.tree, &segs),
            Gap::After => ast::trivia_after(&self.tree, &segs),
            Gap::Inside => ast::trivia_inside(&self.tree, &segs),
            Gap::Comma => unreachable!("only json registers trivia_comma"),
        };
        match read {
            Err(e) if e.is_not_found() => Ok(None),
            other => other.map_err(path_err),
        }
    }

    fn set_gap(&mut self, path: &Path, gap: Gap, lines: &[String]) -> mlua::Result<()> {
        let segs = path.segs();
        match gap {
            Gap::Before => edit::set_trivia_before(&mut self.tree, &segs, lines),
            Gap::After => edit::set_trivia_after(&mut self.tree, &segs, lines),
            Gap::Inside => edit::set_trivia_inside(&mut self.tree, &segs, lines),
            Gap::Comma => unreachable!("only json registers trivia_comma"),
        }
        .map_err(|e| self.edit_fail(e, path))
    }

    fn comment(&self, path: &Path, slot: CommentSlot) -> mlua::Result<Option<String>> {
        let segs = path.segs();
        let read = match slot {
            CommentSlot::Leading => ast::leading_comment(&self.tree, &segs),
            CommentSlot::Trailing => ast::trailing_comment(&self.tree, &segs),
            CommentSlot::Key => ast::key_comment(&self.tree, &segs),
        };
        match read {
            Err(e) if e.is_not_found() => match self.missing_hint(&path.0) {
                Some(hint) => Err(mlua::Error::runtime(format!(
                    "yaml.edit: {}: nothing at {}{hint}",
                    slot.methods().0,
                    path.render()
                ))),
                None => Ok(None),
            },
            other => other.map_err(path_err),
        }
    }

    fn write_comment(
        &mut self,
        path: &Path,
        slot: CommentSlot,
        text: Option<&str>,
    ) -> mlua::Result<()> {
        let segs = path.segs();
        let r = match (slot, text) {
            (CommentSlot::Leading, Some(t)) => edit::set_leading_comment(&mut self.tree, &segs, t),
            (CommentSlot::Leading, None) => edit::remove_leading_comment(&mut self.tree, &segs),
            (CommentSlot::Trailing, Some(t)) => {
                edit::set_trailing_comment(&mut self.tree, &segs, t)
            }
            (CommentSlot::Trailing, None) => edit::remove_trailing_comment(&mut self.tree, &segs),
            (CommentSlot::Key, Some(t)) => edit::set_key_comment(&mut self.tree, &segs, t),
            (CommentSlot::Key, None) => edit::remove_key_comment(&mut self.tree, &segs),
        };
        r.map_err(|e| self.edit_fail_with(e, path, Ctx::default().and_removing(text.is_none())))
    }
}
