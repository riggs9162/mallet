use std::env;

fn main() -> Result<(), String> {
    let port = env::var("SERVER_PORT")
        .map_err(|_| "Set SERVER_PORT")?
        .parse()
        .map_err(|_| "Invalid SERVER_PORT")?;
    let key = env::var("MALLET_KEY").map_err(|_| "Set MALLET_KEY")?;
    let _host = mallet_session::host_persistent(port, &key)?;
    println!("Mallet session listening on port {port}");
    loop {
        std::thread::park();
    }
}
