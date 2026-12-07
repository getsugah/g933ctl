mod cli;
mod gui;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().all(|a| a == "--background") {
        std::process::exit(gui::run(args.iter().any(|a| a == "--background")));
    }
    if let Err(e) = cli::run(&args) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
