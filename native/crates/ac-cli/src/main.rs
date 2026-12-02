//! The `agent-console` binary.

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = ac_cli::cli::run(&args).await;
    std::process::exit(code);
}
