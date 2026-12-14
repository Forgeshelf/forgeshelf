//! Domain vocabulary shared by every layer.
//!
//! Each enum maps to the lowercase string stored in the database and sent
//! over the API (`as_str` / `FromStr`).

use std::fmt;
use std::str::FromStr;

/// Error returned when a stored or received value is not a known variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownVariant {
    pub kind: &'static str,
    pub value: String,
}

impl fmt::Display for UnknownVariant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown {} {:?}", self.kind, self.value)
    }
}

impl std::error::Error for UnknownVariant {}

macro_rules! string_enum {
    ($(#[$meta:meta])* $name:ident: $kind:literal { $($(#[$vmeta:meta])* $variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$vmeta])* $variant),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl FromStr for $name {
            type Err = UnknownVariant;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                match value {
                    $($text => Ok(Self::$variant),)+
                    _ => Err(UnknownVariant { kind: $kind, value: value.to_owned() }),
                }
            }
        }
    };
}

string_enum! {
    /// Instance-wide role of a user account.
    Role: "role" {
        /// Bypasses every permission check.
        Admin => "admin",
        User => "user",
    }
}

string_enum! {
    /// Who a permission grant applies to.
    SubjectKind: "subject kind" {
        User => "user",
        /// A read token used by apt, dnf or F-Droid clients.
        Token => "token",
        /// Unauthenticated clients (public shelves).
        Anonymous => "anonymous",
    }
}

string_enum! {
    /// What a permission grant applies to.
    ObjectKind: "object kind" {
        Instance => "instance",
        Shelf => "shelf",
        Source => "source",
    }
}

string_enum! {
    /// Permission level. A level implies every lower one.
    GrantLevel: "grant level" {
        Read => "read",
        Maintain => "maintain",
        Admin => "admin",
    }
}

string_enum! {
    /// Forge implementation behind a source.
    ForgeKind: "forge kind" {
        Github => "github",
        /// Forgejo and Gitea (same API).
        Forgejo => "forgejo",
        Gitlab => "gitlab",
    }
}

string_enum! {
    /// Package file format of a release asset.
    PackageFormat: "package format" {
        Deb => "deb",
        Rpm => "rpm",
        /// Android application.
        Apk => "apk",
        /// Alpine Linux package (also `.apk`: `<name>-<version>-r<N>.apk`).
        Alpine => "alpine",
        /// Arch Linux package (`.pkg.tar.zst`, `.pkg.tar.xz`).
        Arch => "arch",
        AppImage => "appimage",
        /// A release asset that is not a package (a bare binary or an
        /// archive), kept as the input of a recipe.
        Raw => "raw",
    }
}

string_enum! {
    /// Repository format published by a shelf.
    ShelfFormat: "shelf format" {
        Apt => "apt",
        Rpm => "rpm",
        Fdroid => "fdroid",
        Alpine => "alpine",
        /// pacman.
        Arch => "arch",
        /// An index and stable addresses of the newest AppImages.
        AppImage => "appimage",
    }
}

impl ShelfFormat {
    /// The package format this repository serves.
    pub const fn package_format(self) -> PackageFormat {
        match self {
            Self::Apt => PackageFormat::Deb,
            Self::Rpm => PackageFormat::Rpm,
            Self::Fdroid => PackageFormat::Apk,
            Self::Alpine => PackageFormat::Alpine,
            Self::Arch => PackageFormat::Arch,
            Self::AppImage => PackageFormat::AppImage,
        }
    }
}

string_enum! {
    /// Who may read a shelf.
    Visibility: "visibility" {
        /// Anonymous clients may read it.
        Public => "public",
        /// A user session or a read token is required.
        Private => "private",
    }
}

string_enum! {
    /// Release channel of a shelf snapshot.
    Channel: "channel" {
        Stable => "stable",
        /// Stable releases plus prereleases.
        Prerelease => "prerelease",
    }
}

string_enum! {
    SnapshotStatus: "snapshot status" {
        Building => "building",
        Ready => "ready",
        Failed => "failed",
    }
}

string_enum! {
    TaskStatus: "task status" {
        Queued => "queued",
        Running => "running",
        Succeeded => "succeeded",
        Failed => "failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trips<T>(all: &[T])
    where
        T: Copy + PartialEq + fmt::Debug + fmt::Display + FromStr<Err = UnknownVariant>,
    {
        for value in all {
            assert_eq!(value.to_string().parse::<T>().unwrap(), *value);
        }
    }

    #[test]
    fn every_variant_round_trips_through_its_string() {
        round_trips(Role::ALL);
        round_trips(SubjectKind::ALL);
        round_trips(ObjectKind::ALL);
        round_trips(GrantLevel::ALL);
        round_trips(ForgeKind::ALL);
        round_trips(PackageFormat::ALL);
        round_trips(ShelfFormat::ALL);
        round_trips(Visibility::ALL);
        round_trips(Channel::ALL);
        round_trips(SnapshotStatus::ALL);
        round_trips(TaskStatus::ALL);
    }

    #[test]
    fn unknown_values_are_rejected_with_their_kind() {
        let err = "gold".parse::<Role>().unwrap_err();
        assert_eq!(err.to_string(), r#"unknown role "gold""#);
    }

    #[test]
    fn each_shelf_format_serves_one_package_format() {
        assert_eq!(ShelfFormat::Apt.package_format(), PackageFormat::Deb);
        assert_eq!(ShelfFormat::Rpm.package_format(), PackageFormat::Rpm);
        assert_eq!(ShelfFormat::Fdroid.package_format(), PackageFormat::Apk);
    }
}
