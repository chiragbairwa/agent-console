//! The `agent-console` binary.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_none_or(|arg| arg == "serve")
        && let Err(error) = ac_server::serve::prepare_process_path()
    {
        eprintln!("{error}");
        std::process::exit(1);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("start CLI runtime");
    let code = runtime.block_on(ac_cli::cli::run(&args));
    std::process::exit(code);
}
