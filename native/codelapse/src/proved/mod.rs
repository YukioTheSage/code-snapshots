//! Rules on which it depends that no work is lost and nothing is written outside a
//! workspace. Anneal reads this file itself and proves them for every input, so what is
//! proved is what the program runs. See proofs/README.md.
//!
//! It only reads functions of plain numbers and choices, without tuples, references and
//! conditions in a match. The loops that use them are in path.rs and snapshot.rs.

/// How far the name of a file or folder has been read, one byte after the other.
#[derive(Clone, Copy)]
pub enum Name {
    /// Nothing of it yet. A name cannot be empty.
    Start,
    /// "."
    Dot,
    /// "..", and on Windows all names of dots and spaces alone. It drops those at the end
    /// of a path, so that they can mean another folder.
    Dots,
    /// ".g"
    DotG,
    /// ".gi"
    DotGi,
    /// ".git" or its short name on Windows, "git~1". Dots and spaces can follow there.
    Git,
    /// "g"
    G,
    /// "gi"
    Gi,
    /// "git"
    GitWord,
    /// "git~"
    GitTilde,
    /// None of these, however it goes on.
    Other,
    /// What came before must not be used as a path.
    Bad,
}

/// What a byte means in a name.
#[derive(Clone, Copy)]
pub enum Byte {
    Slash,
    /// It can be in no name.
    Never,
    Dot,
    Space,
    G,
    I,
    T,
    Tilde,
    One,
    Other,
}

pub const fn byte(byte: u8, windows: bool) -> Byte {
    match byte {
        0 => Byte::Never,
        b' ' => Byte::Space,
        b'.' => Byte::Dot,
        b'/' => Byte::Slash,
        b'1' => Byte::One,
        b'~' => Byte::Tilde,
        b'g' | b'G' => Byte::G,
        b'i' | b'I' => Byte::I,
        b't' | b'T' => Byte::T,
        b'\\' | b':' => {
            if windows {
                Byte::Never
            } else {
                Byte::Other
            }
        }
        _ => Byte::Other,
    }
}

/// Reads one more byte of a path.
pub const fn read(name: Name, byte: Byte, windows: bool) -> Name {
    match byte {
        Byte::Never => Name::Bad,
        Byte::Slash => match name {
            Name::Start | Name::Dot | Name::Dots | Name::Git | Name::Bad => Name::Bad,
            _ => Name::Start,
        },
        Byte::Dot => match name {
            Name::Bad => Name::Bad,
            Name::Start => Name::Dot,
            Name::Dot => Name::Dots,
            Name::Dots | Name::Git => with_end(name, windows),
            _ => Name::Other,
        },
        Byte::Space => match name {
            Name::Bad => Name::Bad,
            Name::Start | Name::Dot => with_end(Name::Dots, windows),
            Name::Dots | Name::Git => with_end(name, windows),
            _ => Name::Other,
        },
        Byte::G => match name {
            Name::Bad => Name::Bad,
            Name::Start => Name::G,
            Name::Dot => Name::DotG,
            _ => Name::Other,
        },
        Byte::I => match name {
            Name::Bad => Name::Bad,
            Name::G => Name::Gi,
            Name::DotG => Name::DotGi,
            _ => Name::Other,
        },
        Byte::T => match name {
            Name::Bad => Name::Bad,
            Name::Gi => Name::GitWord,
            Name::DotGi => Name::Git,
            _ => Name::Other,
        },
        Byte::Tilde => match name {
            Name::Bad => Name::Bad,
            Name::GitWord => Name::GitTilde,
            _ => Name::Other,
        },
        Byte::One => match name {
            Name::Bad => Name::Bad,
            Name::GitTilde => with_end(Name::Git, windows),
            _ => Name::Other,
        },
        Byte::Other => match name {
            Name::Bad => Name::Bad,
            _ => Name::Other,
        },
    }
}

/// The name with something at the end that only Windows drops.
const fn with_end(name: Name, windows: bool) -> Name {
    if windows { name } else { Name::Other }
}

/// Whether a path can end here.
pub const fn can_end(name: Name) -> bool {
    !matches!(
        name,
        Name::Start | Name::Dot | Name::Dots | Name::Git | Name::Bad
    )
}

/// Whether a snapshot was made after a jump to an older one, and not after the end of the
/// way that is looked at.
pub const fn is_on_way(sequence: i64, at: i64, end: i64) -> bool {
    if at <= sequence {
        sequence <= end
    } else {
        false
    }
}

/// Where the way goes on before a jump that happened at a sequence. It is left out if it
/// happened after the end: that was on a way that was left.
pub const fn end_before(at: i64, to: i64, end: i64) -> i64 {
    if at <= end { to } else { end }
}

/// Which version of a file a merge takes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Take {
    Ours,
    Theirs,
    /// Both changed it, so that neither can be taken for the other.
    Neither,
}

/// Going by which of three versions of a file are the same: ours, theirs, and the one that
/// both had last.
pub const fn take(ours_is_base: bool, theirs_is_base: bool, is_same: bool) -> Take {
    if ours_is_base {
        Take::Theirs
    } else if is_same || theirs_is_base {
        Take::Ours
    } else {
        Take::Neither
    }
}
