mod app;
mod dialogs;
mod icons;
mod indicator;
mod models;
mod notifications;
mod slots;
mod styles;
mod update_checker;
pub mod uri_handler;
mod views;
mod window;

use app::Application;
use gtk4::glib;

fn main() -> glib::ExitCode {
    #[cfg(target_os = "linux")]
    unsafe {
        // Limit glibc per-thread malloc arenas before spawning GTK/Tokio threads.
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }

    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 2 && args[1] == "--alpm-worker" {
        if let Err(e) = pastor_alpm::run_worker(&args[2..]) {
            eprintln!("ALPM Worker error: {e}");
            std::process::exit(1);
        }
        std::process::exit(0);
    }

    // Inspect CLI args for explicit --lang or --locale overrides
    for (i, arg) in args.iter().enumerate() {
        if arg == "--lang" || arg == "--locale" || arg == "--language" {
            if let Some(val) = args.get(i + 1) {
                pastor_core::set_language(Some(val));
            }
        } else if let Some(val) = arg
            .strip_prefix("--lang=")
            .or_else(|| arg.strip_prefix("--locale="))
        {
            pastor_core::set_language(Some(val));
        }
    }

    tracing_subscriber::fmt::init();

    // Initialize multi-threaded Tokio runtime so async tasks, network timers, and sleeps
    // running in glib futures have an active reactor context.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(4)
        .enable_all()
        .build()
        .expect("Failed to initialize Tokio runtime");
    let _guard = rt.enter();

    let app = Application::new();
    let exit_code = app.run();
    std::process::exit(i32::from(exit_code));
}
