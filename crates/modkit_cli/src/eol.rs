//! Python's text-mode stdout/stderr turn `\n` into `\r\n` on Windows; output keeps that.

pub fn translate(text: &str) -> std::borrow::Cow<'_, str> {
    if cfg!(windows) { text.replace('\n', "\r\n").into() } else { text.into() }
}

macro_rules! print {
    ($($arg:tt)*) => { ::std::print!("{}", $crate::eol::translate(&::std::format!($($arg)*))) };
}
macro_rules! println {
    () => { ::std::print!("{}", $crate::eol::translate("\n")) };
    ($($arg:tt)*) => { ::std::print!("{}", $crate::eol::translate(&::std::format!("{}\n", ::std::format_args!($($arg)*)))) };
}
macro_rules! eprint {
    ($($arg:tt)*) => { ::std::eprint!("{}", $crate::eol::translate(&::std::format!($($arg)*))) };
}
macro_rules! eprintln {
    () => { ::std::eprint!("{}", $crate::eol::translate("\n")) };
    ($($arg:tt)*) => { ::std::eprint!("{}", $crate::eol::translate(&::std::format!("{}\n", ::std::format_args!($($arg)*)))) };
}
