#![doc = include_str!("../README.md")]
#![deny(missing_docs, rustdoc::broken_intra_doc_links)]
#![no_std]

pub mod channel;
pub mod client_protocol;
pub mod cluster;
pub mod frame;
pub mod udp;

/// The book's address: each version's book is under it, at `<BOOK><version>/`
/// (ADR 0197). A message names its section with [`doc_url!`], in the book of its own
/// version; a reader of a message from a driver or a client of another version finds
/// its section under this address too.
pub const BOOK: &str = "https://appshapes.github.io/cavalry/";

/// The URL of a page of the book, or of one section of it, in the book of the calling
/// crate's own version (ADR 0197).
///
/// The page is its path under `docs/` without `.md`, and the section is the `id` that
/// mdBook gives its heading, which `just docs` checks against the built book. With no
/// argument it is the book's own address, which ends with `/`. The URL
/// is a `&'static str` made at compile time, from literals and the calling crate's
/// `CARGO_PKG_VERSION`, so a message that names it does no work at run time to make
/// it. Every error message and every `doctor` finding names its section this way.
///
/// ```
/// const DOC: &str = cavalry_proto::doc_url!("reference/client-protocol", "the-driver-directory");
/// assert_eq!(
///     DOC,
///     concat!(
///         "https://appshapes.github.io/cavalry/",
///         env!("CARGO_PKG_VERSION"),
///         "/reference/client-protocol.html#the-driver-directory",
///     ),
/// );
/// assert_eq!(
///     cavalry_proto::doc_url!(),
///     concat!("https://appshapes.github.io/cavalry/", env!("CARGO_PKG_VERSION"), "/"),
/// );
/// assert_eq!(
///     cavalry_proto::doc_url!("reference/c-abi"),
///     concat!("https://appshapes.github.io/cavalry/", env!("CARGO_PKG_VERSION"), "/reference/c-abi.html"),
/// );
/// ```
#[macro_export]
macro_rules! doc_url {
    () => {
        concat!(
            "https://appshapes.github.io/cavalry/",
            env!("CARGO_PKG_VERSION"),
            "/"
        )
    };
    ($page:literal) => {
        concat!($crate::doc_url!(), $page, ".html")
    };
    ($page:literal, $section:literal) => {
        concat!($crate::doc_url!(), $page, ".html#", $section)
    };
}

/// Whether a shell reads `path` as it stands, so that a command in a message can print it and
/// be typed as printed. At an `&` or a `;` a shell ends the command, and the rest of a path
/// before it can be another directory. A space, a quote and a `$` change the path too. So
/// every character is a letter, a digit or one of `/._-+,:@%`.
///
/// ```
/// assert!(cavalry_proto::is_typed_as_printed("/srv/cavalry-1/log"));
/// assert!(!cavalry_proto::is_typed_as_printed("/srv/a&b"));
/// assert!(!cavalry_proto::is_typed_as_printed("/srv/my logs"));
/// ```
pub fn is_typed_as_printed(path: &str) -> bool {
    path.chars()
        .all(|c| c.is_alphanumeric() || "/._-+,:@%".contains(c))
}

#[cfg(test)]
mod tests {
    use super::BOOK;

    /// The macro's literal and [`BOOK`] are one address, so that a client that reads a
    /// message of another version finds its section where this one would.
    #[test]
    fn the_macro_names_the_books_address_and_this_version() {
        let version = crate::doc_url!().strip_prefix(BOOK);
        assert_eq!(
            version.and_then(|rest| rest.strip_suffix('/')),
            Some(env!("CARGO_PKG_VERSION"))
        );
    }
}
