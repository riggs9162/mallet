use std::env;

fn main() -> Result<(), String> {
    let port = env::var("SERVER_PORT")
        .map_err(|_| "Set SERVER_PORT")?
        .parse()
        .map_err(|_| "Invalid SERVER_PORT")?;
    let key = env::var("MALLET_KEY").map_err(|_| "Set MALLET_KEY")?;
    let shared = match env::var("MALLET_SHARED_KEY") {
        Ok(value) if !value.is_empty() => Some(value),
        Err(env::VarError::NotUnicode(_)) => return Err("Invalid MALLET_SHARED_KEY".into()),
        _ => None,
    };
    let _host = mallet_session::host_rooms(port, &key, shared.as_deref())?;
    println!("Mallet session listening on port {port}");
    loop {
        std::thread::park();
    }
}
