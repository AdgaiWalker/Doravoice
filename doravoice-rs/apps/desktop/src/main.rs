#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // Self-reexec Process 2 dispatch BEFORE creating any Tauri / AppKit / WebView instance.
    if args.iter().any(|arg| arg == "--worker") {
        let code = doravoice_desktop::worker::run_worker_cli();
        std::process::exit(code);
    }

    // Headless Agent Skill / Harness CLI self-dispatch (never initializes GUI / AppKit).
    if dv_core::agent_cli::should_dispatch_cli(&args) {
        let code = dv_core::agent_cli::run_agent_cli(&args, "doravoice");
        std::process::exit(code);
    }

    doravoice_desktop::run_desktop();
}
