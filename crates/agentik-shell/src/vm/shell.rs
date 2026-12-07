use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use rquickjs::object::Property;
use rquickjs::prelude::Rest;
use rquickjs::{
    AsyncContext, AsyncRuntime, CatchResultExt, Ctx, Exception, Function, Promise, Value,
};
use serde_json::Value as Json;
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::error::{Error, Result};
use super::json::JsJson;

/// Resource limits applied to one [`Shell`].
#[derive(Debug, Clone)]
pub struct Limits {
    /// QuickJS heap ceiling. `0` means unlimited.
    pub memory_bytes: usize,
    /// QuickJS interpreter stack ceiling.
    pub stack_bytes: usize,
    /// Bytes of console output kept per run.
    pub output_bytes: usize,
    /// Wall-clock budget for one run, including host calls.
    pub timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory_bytes: 64 * 1024 * 1024,
            stack_bytes: 1024 * 1024,
            output_bytes: 32 * 1024,
            timeout: Duration::from_secs(120),
        }
    }
}

/// Result of one script run.
#[derive(Debug, Default)]
pub struct Outcome {
    pub stdout: String,
    /// JSON view of the script's completion value (top-level `return`).
    pub value: Option<Json>,
}

/// Host callback receiving JSON arguments, with `None` for `undefined`.
/// Its error message becomes a rejected JavaScript `Error`.
pub type AsyncHostFn = Arc<
    dyn Fn(Vec<Option<Json>>) -> BoxFuture<'static, std::result::Result<Json, String>>
        + Send
        + Sync,
>;

/// A QuickJS session with standard JavaScript intrinsics and explicitly
/// registered host functions. Scripts can keep state in `globalThis`.
pub struct Shell {
    limits: Limits,
    engine: Arc<AsyncMutex<Engine>>,
}

struct Engine {
    vm: Option<Vm>,
    hosts: BTreeMap<String, AsyncHostFn>,
}

struct Vm {
    context: AsyncContext,
    active: Arc<Mutex<Option<Arc<Run>>>>,
}

struct Run {
    timeout: Duration,
    deadline: Instant,
    cancel: CancellationToken,
    output_cap: usize,
    overflow: CancellationToken,
    stdout: Mutex<String>,
}

impl Shell {
    pub async fn new(limits: Limits) -> Result<Self> {
        let vm = Vm::new(&limits).await?;
        Ok(Self {
            limits,
            engine: Arc::new(AsyncMutex::new(Engine {
                vm: Some(vm),
                hosts: BTreeMap::new(),
            })),
        })
    }

    /// Expose a global function returning a `Promise`. Registrations survive
    /// VM resets.
    pub async fn register_async(&self, name: &str, f: AsyncHostFn) -> Result<()> {
        let mut engine = self.engine.lock().await;
        if let Some(vm) = &engine.vm {
            vm.register_async(name, Arc::clone(&f)).await?;
        }
        engine.hosts.insert(name.to_owned(), f);
        Ok(())
    }

    /// Evaluate an async function body with top-level `await` and `return`.
    /// Declarations are local to the body. Successful runs also wait for any
    /// outstanding host calls, within the same budget.
    ///
    /// Cancellation, timeout, and output overflow discard the VM and its
    /// script globals. A script error also discards the VM if work is still
    /// queued. Dropping the run future cancels it. Captured stdout is
    /// returned with successful runs.
    pub async fn run(&self, source: &str, cancel: Option<CancellationToken>) -> Result<Outcome> {
        let cancel = cancel.map_or_else(CancellationToken::new, |parent| parent.child_token());
        let _cancel_on_drop = cancel.clone().drop_guard();
        let mut engine = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            engine = Arc::clone(&self.engine).lock_owned() => engine,
        };

        let limits = self.limits.clone();
        let source = source.to_owned();
        let executor = tokio::runtime::Handle::current();
        // Keep interpreter work off the Tokio workers, including on a
        // current-thread runtime where a tight JS loop would stall cancellation.
        tokio::task::spawn_blocking(move || {
            executor.block_on(async {
                if cancel.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                let vm = match engine.vm.take() {
                    Some(vm) => vm,
                    None => match engine.rebuild(&limits).await {
                        Ok(vm) => vm,
                        Err(error) => return Err(error),
                    },
                };
                let (outcome, reusable) = vm.run(&source, &limits, cancel).await;
                if reusable {
                    engine.vm = Some(vm);
                }
                outcome
            })
        })
        .await
        .map_err(engine_error)?
    }
}

impl Engine {
    async fn rebuild(&self, limits: &Limits) -> Result<Vm> {
        let vm = Vm::new(limits).await?;
        for (name, host) in &self.hosts {
            vm.register_async(name, Arc::clone(host)).await?;
        }
        Ok(vm)
    }
}

impl Vm {
    async fn new(limits: &Limits) -> Result<Self> {
        let runtime = AsyncRuntime::new().map_err(engine_error)?;
        runtime.set_memory_limit(limits.memory_bytes).await;
        runtime.set_max_stack_size(limits.stack_bytes).await;
        let context = AsyncContext::full(&runtime).await.map_err(engine_error)?;
        let active: Arc<Mutex<Option<Arc<Run>>>> = Arc::default();
        let interrupt = Arc::clone(&active);
        runtime
            .set_interrupt_handler(Some(Box::new(move || {
                interrupt
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|run| run.interruption().is_some())
            })))
            .await;
        let console_run = Arc::clone(&active);
        context
            .with(move |ctx| install_console(&ctx, console_run))
            .await
            .map_err(engine_error)?;
        Ok(Self { context, active })
    }

    async fn register_async(&self, name: &str, f: AsyncHostFn) -> Result<()> {
        self.context
            .with(|ctx| {
                install_host(&ctx, name, f)
                    .catch(&ctx)
                    .map_err(engine_error)
            })
            .await
    }

    async fn run(
        &self,
        source: &str,
        limits: &Limits,
        cancel: CancellationToken,
    ) -> (Result<Outcome>, bool) {
        let Some(deadline) = Instant::now().checked_add(limits.timeout) else {
            return (Err(engine_error("invalid script timeout")), true);
        };
        let run = Arc::new(Run {
            timeout: limits.timeout,
            deadline,
            cancel,
            output_cap: limits.output_bytes,
            overflow: CancellationToken::new(),
            stdout: Mutex::default(),
        });
        *self.active.lock().unwrap() = Some(Arc::clone(&run));
        let runtime = self.context.runtime();
        let evaluated = async {
            let value = self
                .context
                .async_with(async |ctx| evaluate(ctx, source).await)
                .await
                .map_err(|error| Error::Script(error.to_string()))??;
            runtime
                .idle()
                .await
                .map_err(|error| Error::Script(error.to_string()))?;
            Ok(value)
        };
        let result = tokio::select! {
            biased;
            _ = run.cancel.cancelled() => Err(Error::Cancelled),
            _ = run.overflow.cancelled() => Err(Error::OutputOverflow(run.output_cap)),
            _ = tokio::time::sleep_until(run.deadline) => Err(Error::Timeout(run.timeout)),
            result = evaluated => result,
        };
        let interrupted = run.interruption();
        *self.active.lock().unwrap() = None;
        // Discard any scheduler work that could otherwise resume during
        // a later run. A plain script error can keep a quiescent VM.
        let reusable = interrupted.is_none() && (result.is_ok() || !runtime.is_job_pending().await);
        let outcome = interrupted.map_or(result, Err).map(|value| Outcome {
            stdout: std::mem::take(&mut *run.stdout.lock().unwrap()),
            value,
        });
        (outcome, reusable)
    }
}

impl Run {
    fn interruption(&self) -> Option<Error> {
        if self.cancel.is_cancelled() {
            Some(Error::Cancelled)
        } else if self.overflow.is_cancelled() {
            Some(Error::OutputOverflow(self.output_cap))
        } else if Instant::now() >= self.deadline {
            Some(Error::Timeout(self.timeout))
        } else {
            None
        }
    }

    fn write(&self, text: &str) -> bool {
        let mut stdout = self.stdout.lock().unwrap();
        let room = self.output_cap - stdout.len();
        if text.len() > room {
            stdout.push_str(&text[..text.floor_char_boundary(room)]);
            self.overflow.cancel();
            false
        } else {
            stdout.push_str(text);
            true
        }
    }
}

fn install_host<'js>(ctx: &Ctx<'js>, name: &str, f: AsyncHostFn) -> rquickjs::Result<()> {
    // Receive the context as a call argument. Capturing it in a globally
    // registered function would keep the context alive at runtime teardown.
    let host = move |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<Promise<'js>> {
        let args = args
            .0
            .iter()
            .map(|arg| JsJson::read(&ctx, arg))
            .collect::<rquickjs::Result<Vec<_>>>()
            .catch(&ctx)
            .map_err(|error| error.to_string());
        let f = Arc::clone(&f);
        let (promise, resolve, reject) = ctx.promise()?;
        let call_ctx = ctx.clone();
        ctx.spawn(async move {
            let result = match args {
                Ok(args) => f(args).await,
                Err(message) => Err(message),
            };
            let settled: rquickjs::Result<()> = match result {
                Ok(json) => resolve.call((JsJson(json),)),
                Err(message) => Exception::from_message(call_ctx.clone(), &message)
                    .and_then(|error| reject.call((error,))),
            };
            // A conversion or allocation failure can also reject the promise.
            if let Err(error) = settled {
                let reason = match rquickjs::CaughtError::from_error(&call_ctx, error) {
                    rquickjs::CaughtError::Exception(error) => error.into_object().into_value(),
                    rquickjs::CaughtError::Value(value) => value,
                    rquickjs::CaughtError::Error(_) => Value::new_undefined(call_ctx.clone()),
                };
                let _ = reject.call::<_, ()>((reason,)).catch(&call_ctx);
            }
        });
        Ok(promise)
    };
    let function = Function::new(ctx.clone(), host)?.with_name(name)?;
    ctx.globals().prop(
        name,
        Property::from(function)
            .writable()
            .configurable()
            .enumerable(),
    )
}

fn install_console<'js>(
    ctx: &Ctx<'js>,
    active: Arc<Mutex<Option<Arc<Run>>>>,
) -> rquickjs::Result<()> {
    let print = move |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<()> {
        let Some(run) = active.lock().unwrap().clone() else {
            return Ok(());
        };
        for (index, arg) in args.0.iter().enumerate() {
            if (index > 0 && !run.write(" ")) || !run.write(&render(&ctx, arg)) {
                return Err(Exception::throw_message(
                    &ctx,
                    "script output limit exceeded",
                ));
            }
        }
        if !run.write("\n") {
            return Err(Exception::throw_message(
                &ctx,
                "script output limit exceeded",
            ));
        }
        Ok(())
    };
    let print = Function::new(ctx.clone(), print)?;
    let console = rquickjs::Object::new(ctx.clone())?;
    for method in ["log", "info", "warn", "error", "debug"] {
        console.set(method, print.clone())?;
    }
    let globals = ctx.globals();
    globals.set("print", print)?;
    globals.set("console", console)
}

async fn evaluate<'js>(ctx: Ctx<'js>, source: &str) -> Result<Option<Json>> {
    // The async IIFE already supplies a promise for the script's result.
    let promise: Promise = ctx
        .eval(format!("(async () => {{\n{source}\n}})()"))
        .catch(&ctx)
        .map_err(script_error)?;
    let value = promise
        .into_future::<Value>()
        .await
        .catch(&ctx)
        .map_err(script_error)?;
    JsJson::read(&ctx, &value).catch(&ctx).map_err(script_error)
}

fn render<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> String {
    if let Some(text) = value.as_string() {
        return text.to_string().unwrap_or_default();
    }
    ctx.json_stringify(value)
        .catch(ctx)
        .ok()
        .flatten()
        .and_then(|text| text.to_string().ok())
        .unwrap_or_else(|| {
            if value.is_undefined() {
                "undefined"
            } else {
                "?"
            }
            .to_owned()
        })
}

fn script_error(error: impl std::fmt::Display) -> Error {
    Error::Script(error.to_string())
}

fn engine_error(error: impl std::fmt::Display) -> Error {
    Error::Engine(error.to_string())
}
