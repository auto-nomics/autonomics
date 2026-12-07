//! JSON conversion at the QuickJS boundary.

use rquickjs::{Ctx, Error, IntoJs, Value};
use serde_json::Value as Json;

pub(super) struct JsJson(pub Json);

impl JsJson {
    /// Keep `undefined` distinct from JSON `null`.
    pub(super) fn read<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> rquickjs::Result<Option<Json>> {
        if value.is_undefined() {
            return Ok(None);
        }
        let text = ctx
            .json_stringify(value)?
            .ok_or_else(|| Error::new_from_js(value.type_name(), "JSON"))?
            .to_string()?;
        serde_json::from_str(&text)
            .map(Some)
            .map_err(|error| Error::new_from_js_message("JavaScript", "JSON", error.to_string()))
    }
}

impl<'js> IntoJs<'js> for JsJson {
    fn into_js(self, ctx: &Ctx<'js>) -> rquickjs::Result<Value<'js>> {
        ctx.json_parse(self.0.to_string())
    }
}
