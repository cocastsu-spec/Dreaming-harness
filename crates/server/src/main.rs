use dreaming_server::{application, service::Service};
use std::{env, net::Ipv4Addr, path::PathBuf};

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if !(3..=4).contains(&args.len()) {
        return Err(
            "usage: dreaming-server PRIVATE_DATA_DIR PROJECT_DIR TRUSTED_UI_DIST [PORT]".into(),
        );
    }
    let port = match args.get(3) {
        Some(p) => p.to_str().ok_or("invalid port")?.parse::<u16>()?,
        None => 0,
    };
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let addr = listener.local_addr()?;
    let service = Service::open(&PathBuf::from(&args[0]), &PathBuf::from(&args[1]))?;
    let (app, code) = application(service, &PathBuf::from(&args[2]), addr.port())?;
    println!(
        "{}",
        serde_json::json!({"url":format!("http://{addr}"),"token":code})
    );
    axum::serve(listener, app).await?;
    Ok(())
}
