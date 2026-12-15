#[cfg(target_os = "linux")]
mod backend;

#[cfg(target_os = "linux")]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    env_logger::init();
    backend::serve().await
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("RustyFiles' file chooser portal requires Linux.");
    std::process::exit(1);
}
