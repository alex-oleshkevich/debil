//! One way to everything that happens where a folder is. A table names the functions; from it
//! come both the side that asks and the side that answers. Whether the folder is on another
//! computer is only looked at here.
//!
//! With `DEBIL_LINES=1` calls on this computer go through JSON too, as they would to another.

use crate::host::{self, Host};
use anyhow::Result;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// Whether everything is said as lines of JSON, also inside this program.
pub fn as_lines() -> bool {
    static LINES: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("DEBIL_LINES").is_some_and(|v| !v.is_empty()));
    *LINES
}

/// Functions of the module `$here`, which only know this computer, for folders anywhere. The
/// first argument tells which computer it is, or `at` does. If that one cannot be asked, the
/// answer is the error, what `or` makes of it, or an empty one.
macro_rules! calls {
    ($here:ident: $($rest:tt)*) => {
        $crate::calls::calls! { $here at $crate::calls::place: $($rest)* }
    };
    ($here:ident at $at:path: $(
        $(#[$about:meta])*
        fn $name:ident($first:ident: $of:ty $(, $arg:ident: $type:ty)* $(,)?) $(-> $back:ty)?
            $(, or $or:expr)?;
    )*) => {
        $(
            $(#[$about])*
            pub fn $name($first: $of $(, $arg: $type)*) $(-> $back)? {
                $crate::calls::call(
                    $at($first),
                    concat!(module_path!(), ".", stringify!($name)),
                    ($first, $($arg,)*),
                    |($first, $($arg,)*)| $here::$name($first $(, $arg)*),
                    $crate::calls::bad!($($or)?),
                )
            }
        )*

        /// Does here what somebody asks from another computer.
        pub(crate) fn answer(
            name: &str,
            args: serde_json::Value,
        ) -> anyhow::Result<serde_json::Value> {
            match name {
                $(stringify!($name) => {
                    let ($first, $($arg,)*): (
                        <$of as $crate::calls::Arg<'_>>::Own,
                        $(<$type as $crate::calls::Arg<'_>>::Own,)*
                    ) = serde_json::from_value(args)?;
                    $crate::calls::said($here::$name(
                        $crate::calls::Arg::lend(&$first),
                        $($crate::calls::Arg::lend(&$arg),)*
                    ))
                })*
                _ => anyhow::bail!("the server does not know {name} of {}", module_path!()),
            }
        }
    };
}

macro_rules! bad {
    () => { $crate::calls::Answer::bad };
    ($or:expr) => { $or };
}
pub(crate) use bad;
pub(crate) use calls;

pub(crate) fn call<A: Serialize, R: Answer>(
    host: Option<Host>,
    name: &str,
    args: A,
    here: impl FnOnce(A) -> R,
    bad: impl FnOnce(anyhow::Error) -> R,
) -> R {
    let said = match &host {
        Some(host) => host.call(name, args),
        None if as_lines() => through_lines(name, args),
        None => return here(args),
    };
    match said {
        Ok(good) => R::good(match host {
            Some(host) => Far::at(good, &host),
            None => good,
        }),
        Err(error) => bad(error),
    }
}

fn through_lines<T: DeserializeOwned>(name: &str, args: impl Serialize) -> Result<T> {
    let args = serde_json::from_str(&serde_json::to_string(&args)?)?;
    let said = serde_json::to_string(&crate::serve::answer(name, args)?)?;
    Ok(serde_json::from_str(&said)?)
}

pub(crate) fn said(answer: impl Answer) -> Result<Value> {
    Ok(serde_json::to_value(answer.told()?)?)
}

// ---- Where something is ----

pub(crate) fn place(what: impl Placed) -> Option<Host> {
    what.host()
}

pub trait Placed {
    fn host(&self) -> Option<Host>;
}

impl Placed for &Path {
    fn host(&self) -> Option<Host> {
        host::of(self)
    }
}

impl Placed for &[PathBuf] {
    fn host(&self) -> Option<Host> {
        host::of(self.first()?)
    }
}

// ---- Arguments ----

/// How an argument is kept on the other side while the function runs.
pub trait Arg<'a>: Sized {
    type Own: DeserializeOwned + 'a;
    fn lend(own: &'a Self::Own) -> Self;
}

macro_rules! args {
    ($($(@$t:ident)? $type:ty, $own:ty, |$lent:ident| $lend:expr;)*) => {
        $(impl<'a $(, $t: DeserializeOwned + 'a)?> Arg<'a> for $type {
            type Own = $own;
            fn lend($lent: &'a $own) -> Self {
                $lend
            }
        })*
    };
}

args! {
    &'a Path, PathBuf, |own| own;
    &'a str, String, |own| own;
    @T &'a T, T, |own| own;
    @T &'a [T], Vec<T>, |own| own;
    Option<&'a str>, Option<String>, |own| own.as_deref();
    @T Option<&'a T>, Option<T>, |own| own.as_ref();
    @T Option<&'a [T]>, Option<Vec<T>>, |own| own.as_deref();
    bool, bool, |own| *own;
    u64, u64, |own| *own;
    usize, usize, |own| *own;
}

// ---- Answers ----

/// Something that is told by another computer. Its paths become ours.
pub trait Far: Sized {
    fn at(self, _: &Host) -> Self {
        self
    }
}

/// Without paths that anybody uses as such.
macro_rules! same {
    ($($type:ty),* $(,)?) => { $(impl $crate::calls::Far for $type {})* };
}
pub(crate) use same;

same!((), bool, u8, u64, usize, String, Bytes, BTreeSet<String>);

impl Far for PathBuf {
    fn at(self, host: &Host) -> Self {
        // Others are below a folder that is known.
        match self.is_absolute() {
            true => host.join(self),
            false => self,
        }
    }
}

impl<T: Far> Far for Option<T> {
    fn at(self, host: &Host) -> Self {
        self.map(|one| one.at(host))
    }
}

impl<T: Far> Far for Vec<T> {
    fn at(self, host: &Host) -> Self {
        self.into_iter().map(|one| one.at(host)).collect()
    }
}

impl<A: Far, B: Far> Far for (A, B) {
    fn at(self, host: &Host) -> Self {
        (self.0.at(host), self.1.at(host))
    }
}

/// What a function gives back, with or without a word for what went wrong.
pub trait Answer: Sized {
    type Good: Far + Serialize + DeserializeOwned;
    fn good(good: Self::Good) -> Self;
    fn bad(error: anyhow::Error) -> Self;
    fn told(self) -> Result<Self::Good>;
}

impl<T: Far + Default + Serialize + DeserializeOwned> Answer for T {
    type Good = T;
    fn good(good: T) -> Self {
        good
    }
    fn bad(_: anyhow::Error) -> Self {
        T::default()
    }
    fn told(self) -> Result<T> {
        Ok(self)
    }
}

impl<T: Far + Serialize + DeserializeOwned> Answer for Result<T> {
    type Good = T;
    fn good(good: T) -> Self {
        Ok(good)
    }
    fn bad(error: anyhow::Error) -> Self {
        Err(error)
    }
    fn told(self) -> Result<T> {
        self
    }
}

/// The content of a file, which JSON would make several times as long.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bytes(pub Vec<u8>);

impl Serialize for Bytes {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&STANDARD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let text = String::deserialize(from)?;
        STANDARD.decode(text).map(Self).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{customize, git, host, search};

    #[test]
    fn lines_say_the_same_as_a_call() {
        let dir = git::tests::repo();
        let dir = dir.path();
        std::fs::write(dir.join("a.txt"), [b'a', b'\n', 0xff, 0]).unwrap();
        std::fs::write(dir.join("b.txt"), "one\ntwo\n").unwrap();
        let bytes: Bytes = through_lines("host.content", (dir.join("a.txt"),)).unwrap();
        assert_eq!(bytes.0, host::read(&dir.join("a.txt")).unwrap());
        let base: Option<&str> = None;
        let look: git::Look = through_lines("git.look", (dir, base, 9999, true)).unwrap();
        assert_eq!(look.text, git::look(dir, base, 9999, true).unwrap().text);
        assert_eq!(look.root, host::canonicalize(dir).unwrap());
        let seen = git::Seen::default();
        let touched: (Vec<(PathBuf, u8)>, git::Seen) =
            through_lines("git.touched", (dir, &seen)).unwrap();
        assert_eq!(touched, git::touched(dir, &seen));
        assert_eq!(touched.0.len(), 2);
        let files: (Vec<PathBuf>, bool) = through_lines("search.files", (dir, 1)).unwrap();
        assert_eq!(files, search::files(dir, 1));
        assert!(files.1);
        let found: customize::Customizations =
            through_lines("customize.load", (dir, false)).unwrap();
        assert_eq!(found.problems, customize::load(dir, false).problems);
        let error = through_lines::<()>("git.stage", (dir.join("missing"), [""; 0], true));
        let said = git::stage(&dir.join("missing"), &[], true).unwrap_err();
        assert_eq!(error.unwrap_err().to_string(), said.to_string());
        for name in ["git.nothing", "nothing.root", "nothing"] {
            assert!(through_lines::<()>(name, (dir,)).is_err(), "{name}");
        }
    }

    #[test]
    fn an_answer_has_our_paths() {
        let host = Host::ssh("s").unwrap();
        let found = (vec![PathBuf::from("/a/b"), "below/c".into()], Some(PathBuf::from("/d")));
        let (list, one) = found.at(&host);
        assert_eq!(list, [host.join("/a/b"), "below/c".into()]);
        assert_eq!(one, Some(host.join("/d")));
    }
}
