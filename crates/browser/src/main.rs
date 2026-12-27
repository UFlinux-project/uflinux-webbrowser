fn main() -> std::process::ExitCode {
    browser_engine::subprocess();
    browser_engine::startup_mark("main");
    browser_core::locale();
    browser_ui::run().into()
}
