#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if std::env::args().nth(1).as_deref() == Some(token_sidebar_lib::STATUSLINE_FLAG) {
        return token_sidebar_lib::run_statusline();
    }
    token_sidebar_lib::run()
}
