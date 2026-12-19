#[cfg(unix)]
mod server;

#[cfg(unix)]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    server::run().await
}

#[cfg(not(unix))]
fn main() {
    eprintln!("autonomics-executor requires Unix");
    std::process::exit(1);
}
