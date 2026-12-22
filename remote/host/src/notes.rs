use std::fmt::Arguments;
use std::io::{Write, stderr};

pub fn write(text: Arguments) {
    writeln!(stderr(), "{text}").ok();
}

macro_rules! note {
    ($($text:tt)*) => {
        crate::notes::write(format_args!($($text)*))
    };
}

pub(crate) use note;
