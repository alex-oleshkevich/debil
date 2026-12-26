//! Runs on another computer for the app, which copies it there and starts it over ssh.

fn main() -> anyhow::Result<()> {
    // Only the tests let ssh ask through this program.
    if let Some(done) = debil_core::askpass::answer() {
        return done;
    }
    if let Some(dir) = std::env::current_exe()?.parent()
        && let Err(error) = debil_core::certificates::provide(dir)
    {
        eprintln!("no certificates: {error:#}");
    }
    debil_core::serve::run()
}
