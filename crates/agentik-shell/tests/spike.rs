//! Engine spike: proves the properties the agent shell relies on.
//!
//! Run with `cargo test -p agentik-shell --test spike -- --nocapture`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use agentik_shell::vm::{AsyncHostFn, Error, Limits, Shell};
use futures::future::BoxFuture;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

fn limits(timeout: Duration) -> Limits {
    Limits {
        timeout,
        ..Limits::default()
    }
}

/// A host function that records its calls and answers after `delay`.
fn echo_tool(delay: Duration, calls: Arc<AtomicUsize>) -> AsyncHostFn {
    Arc::new(move |args| {
        calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            tokio::time::sleep(delay).await;
            Ok(json!({ "echo": args }))
        }) as BoxFuture<'static, Result<Value, String>>
    })
}

#[tokio::test]
async fn scripts_print_return_and_keep_state() {
    let shell = Shell::new(limits(Duration::from_secs(5))).await.unwrap();
    let run = shell
        .run("globalThis.x = 1; console.log('a', {b: [1, 2]}, x);", None)
        .await;
    let run = run.unwrap();
    assert_eq!(run.stdout, "a {\"b\":[1,2]} 1\n");
    assert_eq!(run.value, None);

    let run = shell
        .run("x += 1; const d = new Map([[1, '一']]); return {x, d: [...d], re: 'a1b2'.match(/\\d/g)};", None)
        .await;
    let run = run.unwrap();
    assert_eq!(
        run.value,
        Some(json!({"x": 2, "d": [[1, "一"]], "re": ["1", "2"]}))
    );
}

#[tokio::test]
async fn host_calls_await_resolve_and_reject() {
    let calls = Arc::new(AtomicUsize::new(0));
    let shell = Shell::new(limits(Duration::from_secs(5))).await.unwrap();
    shell
        .register_async(
            "echo",
            echo_tool(Duration::from_millis(20), Arc::clone(&calls)),
        )
        .await
        .unwrap();
    shell
        .register_async(
            "boom",
            Arc::new(|_| Box::pin(async { Err("token missing".to_owned()) })),
        )
        .await
        .unwrap();

    let run = shell
        .run(
            r#"
            const [a, b] = await Promise.all([echo({q: "brca1", limit: 3}), echo(undefined, null)]);
            let message = "";
            try { await boom(); } catch (e) { message = e.message; }
            const pending = echo().then(() => { globalThis.completed = true; });
            return { a: a.echo, b: b.echo, message, pending: pending instanceof Promise };
            "#,
            None,
        )
        .await;
    let run = run.unwrap();
    assert_eq!(
        run.value,
        Some(json!({
            "a": [{"q": "brca1", "limit": 3}],
            "b": [null, null],
            "message": "token missing",
            "pending": true,
        }))
    );
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    let run = shell.run("return globalThis.completed;", None).await;
    assert_eq!(run.unwrap().value, Some(json!(true)));
}

#[tokio::test]
async fn infinite_loop_hits_the_deadline() {
    let started = Instant::now();
    let shell = Shell::new(limits(Duration::from_millis(50))).await.unwrap();
    let run = shell.run("while (true) {}", None).await;
    assert_eq!(run.unwrap_err(), Error::Timeout(Duration::from_millis(50)));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );

    // The shell still works afterwards.
    let run = shell.run("return 7;", None).await;
    assert_eq!(run.unwrap().value, Some(json!(7)));
}

#[tokio::test]
async fn infinite_loop_honours_cancellation() {
    let shell = Shell::new(limits(Duration::from_secs(60))).await.unwrap();
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        trigger.cancel();
    });
    let run = shell.run("for (;;) {}", Some(cancel)).await;
    assert_eq!(run.unwrap_err(), Error::Cancelled);
}

#[tokio::test]
async fn deadline_also_covers_a_hung_host_call() {
    let shell = Shell::new(limits(Duration::from_millis(50))).await.unwrap();
    let (call_lifetime, mut dropped) = tokio::sync::oneshot::channel::<()>();
    let call_lifetime = std::sync::Mutex::new(Some(call_lifetime));
    shell
        .register_async(
            "hang",
            Arc::new(move |_| {
                let call_lifetime = call_lifetime.lock().unwrap().take().unwrap();
                Box::pin(async move {
                    let _call_lifetime = call_lifetime;
                    std::future::pending().await
                })
            }),
        )
        .await
        .unwrap();
    let run = shell.run("globalThis.stale = 1; await hang();", None).await;
    assert_eq!(run.unwrap_err(), Error::Timeout(Duration::from_millis(50)));
    assert!(matches!(
        dropped.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    ));
    let run = shell.run("return [typeof stale, typeof hang];", None).await;
    assert_eq!(run.unwrap().value, Some(json!(["undefined", "function"])));
}

#[tokio::test]
async fn queued_cancellation_does_not_interrupt_another_script() {
    let shell = Shell::new(limits(Duration::from_secs(5))).await.unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let host_started = Arc::clone(&started);
    let host_release = Arc::clone(&release);
    shell
        .register_async(
            "gate",
            Arc::new(move |_| {
                let started = Arc::clone(&host_started);
                let release = Arc::clone(&host_release);
                Box::pin(async move {
                    started.notify_one();
                    release.notified().await;
                    Ok(json!(7))
                })
            }),
        )
        .await
        .unwrap();

    let cancel = CancellationToken::new();
    let active = shell.run("return await gate();", None);
    let queued = async {
        started.notified().await;
        let queued = shell.run("globalThis.unexpected = true;", Some(cancel.clone()));
        tokio::pin!(queued);
        assert!(futures::poll!(&mut queued).is_pending());
        cancel.cancel();
        assert_eq!(queued.await.unwrap_err(), Error::Cancelled);
        release.notify_one();
    };
    let (active, ()) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(active, queued)
    })
    .await
    .expect("the active and queued runs should finish");
    assert_eq!(active.unwrap().value, Some(json!(7)));
    let run = shell.run("return typeof unexpected;", None).await;
    assert_eq!(run.unwrap().value, Some(json!("undefined")));
}

#[tokio::test]
async fn heap_limit_stops_allocation_loops() {
    let shell = Shell::new(Limits {
        memory_bytes: 16 * 1024 * 1024,
        ..limits(Duration::from_secs(5))
    })
    .await
    .unwrap();
    let run = shell
        .run(
            "const all = []; while (true) all.push(new Array(100000).fill(1)); return all.length;",
            None,
        )
        .await;
    eprintln!("heap limit: {:?}", run);
    assert!(matches!(run, Err(Error::Script(message)) if message.contains("out of memory")));
    let run = shell.run("return 1;", None).await;
    run.unwrap();
}

#[tokio::test]
async fn deep_recursion_is_a_script_error() {
    let shell = Shell::new(limits(Duration::from_secs(5))).await.unwrap();
    let run = shell.run("const f = () => f(); return f();", None).await;
    match &run {
        Err(Error::Script(message)) => {
            eprintln!("recursion: {message}");
        }
        other => panic!("expected a script error, got {other:?}"),
    }
}

#[tokio::test]
async fn output_is_capped() {
    let shell = Shell::new(Limits {
        output_bytes: 1024,
        ..limits(Duration::from_secs(5))
    })
    .await
    .unwrap();
    let run = shell
        .run("while (true) console.log('0123456789');", None)
        .await;
    assert_eq!(run.unwrap_err(), Error::OutputOverflow(1024));
    let run = shell.run("print('x'.repeat(1023));", None).await.unwrap();
    assert_eq!(run.stdout.len(), 1024);
}

#[tokio::test]
async fn no_file_process_or_network_surface() {
    let shell = Shell::new(limits(Duration::from_secs(5))).await.unwrap();
    let run = shell
        .run(
            r#"
            const imports = await Promise.allSettled([import('std'), import('os')]);
            return {
              std: typeof std, os: typeof os, require: typeof require,
              fetch: typeof fetch, process: typeof process, eval: typeof eval,
              setTimeout: typeof setTimeout,
              imports: imports.map(result => result.status),
            };
            "#,
            None,
        )
        .await;
    let run = run.unwrap();
    let value = run.value.expect("script should run");
    for name in ["std", "os", "require", "fetch", "process", "setTimeout"] {
        assert_eq!(value[name], json!("undefined"), "{name} is reachable");
    }
    assert_eq!(value["imports"], json!(["rejected", "rejected"]));
}

#[tokio::test]
async fn runtime_startup_cost() {
    const N: usize = 50;
    let started = Instant::now();
    let mut startup = Duration::ZERO;
    for _ in 0..N {
        let before = Instant::now();
        let shell = Shell::new(limits(Duration::from_secs(5))).await.unwrap();
        startup += before.elapsed();
        shell
            .register_async("echo", Arc::new(|_| Box::pin(async { Ok(json!(1)) })))
            .await
            .unwrap();
        let run = shell.run("return await echo(1);", None).await;
        assert_eq!(run.unwrap().value, Some(json!(1)));
    }
    eprintln!(
        "VM creation: {:?}; creation + registration + one host call + teardown: {:?} ({} samples)",
        startup / N as u32,
        started.elapsed() / N as u32,
        N
    );
}
