//! Synchronous QuickJS evaluation for callers that cannot await host functions.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use rquickjs::prelude::Rest;
use rquickjs::{CatchResultExt, CaughtError, Context, Ctx, Exception, Function, Runtime, Value};
use serde_json::Value as Json;

use super::json::JsJson;
use super::{Error, Limits, Result};

type Dispatch = dyn FnMut(&str, Vec<Option<Json>>) -> std::result::Result<Json, String>;

/// Evaluate a script with synchronous JSON host functions. The last expression
/// is the result. Jobs and async host functions are handled by [`super::Shell`].
pub fn eval_sync(
    source: &str,
    limits: &Limits,
    host_names: &[&'static str],
    dispatch: impl FnMut(&str, Vec<Option<Json>>) -> std::result::Result<Json, String> + 'static,
) -> Result<Option<Json>> {
    let deadline = Instant::now()
        .checked_add(limits.timeout)
        .ok_or_else(|| Error::Engine("invalid script timeout".into()))?;
    let runtime = Runtime::new().map_err(|error| Error::Engine(error.to_string()))?;
    runtime.set_memory_limit(limits.memory_bytes);
    runtime.set_max_stack_size(limits.stack_bytes);
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let context = Context::full(&runtime).map_err(|error| Error::Engine(error.to_string()))?;
    let dispatch: Rc<RefCell<Dispatch>> = Rc::new(RefCell::new(dispatch));
    let result = context.with(|ctx| {
        for &name in host_names {
            install(&ctx, name, Rc::clone(&dispatch))
                .map_err(|error| Error::Engine(error.to_string()))?;
        }
        let value: Value = ctx.eval(source).catch(&ctx).map_err(script_error)?;
        if value.is_promise() {
            return Err(Error::Script(
                "synchronous scripts cannot return a Promise".into(),
            ));
        }
        JsJson::read(&ctx, &value)
            .catch(&ctx)
            .map_err(|error| Error::Script(error.to_string()))
    });
    if Instant::now() >= deadline {
        return Err(Error::Timeout(limits.timeout));
    }
    result
}

fn install<'js>(
    ctx: &Ctx<'js>,
    name: &'static str,
    dispatch: Rc<RefCell<Dispatch>>,
) -> rquickjs::Result<()> {
    let function = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<JsJson> {
            let args = args
                .0
                .iter()
                .map(|arg| JsJson::read(&ctx, arg))
                .collect::<rquickjs::Result<Vec<_>>>()?;
            dispatch.borrow_mut()(name, args)
                .map(JsJson)
                .map_err(|message| Exception::throw_message(&ctx, &message))
        },
    )?;
    ctx.globals().set(name, function)
}

fn script_error(error: CaughtError<'_>) -> Error {
    if let CaughtError::Exception(exception) = &error {
        if let Ok(name) = exception.get::<_, String>("name") {
            if name != "Error" {
                return Error::Script(format!("{name}: {error}"));
            }
        }
    }
    Error::Script(error.to_string())
}
