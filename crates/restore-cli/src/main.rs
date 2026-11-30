//! `arka-restore`: see the library and `arka-restore --help`.

fn main() {
    let mut stdout = std::io::stdout().lock();
    let code = arka_restore::run(std::env::args_os().skip(1), &mut stdout);
    drop(stdout);
    std::process::exit(code);
}
