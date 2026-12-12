//! Translations, through gettext.
//!
//! Every user-facing string goes through [`i18n`] (or its plural and
//! placeholder variants), which looks it up in the catalogue for the
//! session's language and falls back to the English source string. The
//! catalogues are compiled from `po/<lang>.po` into `<localedir>/<lang>/
//! LC_MESSAGES/hylki.mo` — by the Flatpak build for installs, by
//! `tools/build-locale.sh` for a source-tree run. `tools/update-pot.sh`
//! regenerates the template (`po/hylki.pot`) from the source; translators
//! only ever touch `po/<lang>.po`.
//!
//! A word that translates differently by where it is used goes through
//! [`i18n_c`] with a context, which translators see as `msgctxt`.
//!
//! Placeholders are named: `i18n_f("Marked {n} messages", &[("n", &n)])`,
//! so a translation can reorder them. Plurals go through `ni18n`, which
//! picks the right form for the language rather than an English `s`.

use std::path::{Path, PathBuf};

use gettextrs::LocaleCategory;

const DOMAIN: &str = "hylki";
static DIRECT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// On a C-only runtime, select an installed catalogue in LANGUAGE order.
fn catalogue_language<'a>(languages: &'a str, available: impl Fn(&str) -> bool) -> &'a str {
    for locale in languages.split(':').filter(|s| !s.is_empty()) {
        let code = locale.split(['.', '@']).next().unwrap_or_default();
        let lang = code.split(['_', '-']).next().unwrap_or_default();
        if matches!(lang, "C" | "POSIX" | "en") {
            break;
        }
        for name in [code, lang] {
            if !name.is_empty()
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && available(name)
            {
                return name;
            }
        }
    }
    "en"
}

fn direct_language(dir: &Path) {
    let languages = std::env::var("LANGUAGE")
        .unwrap_or_default()
        .replace('-', "_");
    let code = catalogue_language(&languages, |name| {
        dir.join(name).join("LC_MESSAGES/hylki.mo").is_file()
    });
    patois::init(DOMAIN, dir, code);
}

/// The values of the locale variables that are set, in the order gettext
/// consults them for messages: `LANGUAGE` (a list of languages) first when
/// `with_language`, then `LC_ALL`, `LC_MESSAGES` and `LANG`. Read lazily, so
/// a caller that stops at the first match reads no further.
pub(crate) fn locale_env(with_language: bool) -> impl Iterator<Item = String> {
    const VARS: [&str; 4] = ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"];
    VARS[usize::from(!with_language)..]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
}

fn needs_message_locale(locale: &str) -> bool {
    matches!(locale.split('.').next(), Some("" | "C" | "POSIX"))
}

/// Bind the text domain. Called once, first thing in `main`, before GTK
/// (which would otherwise set the locale without our domain in place).
pub(crate) fn init() {
    // A language chosen in Settings (#179) goes to gettext through
    // LANGUAGE, which it consults on every lookup, ahead of the locale.
    // Single-threaded here, so setting the environment is safe.
    let chosen = crate::config::load_language();
    apply_language(&chosen);
    let requested = locale_env(false).find(|v| !v.is_empty()).unwrap_or_default();
    // SAFETY: called once at the very start of main, before any other
    // thread exists (setlocale is not thread-safe).
    let missing = unsafe { gettextrs::setlocale(LocaleCategory::LcAll, "") }.is_none();
    if missing {
        // The session's locale is one the C library here lacks (a Flatpak
        // runtime without that language's locale extension), which leaves
        // the process in the ASCII "C" locale, and every child inherits the
        // environment that put it there. WebKit starts its web process
        // through flatpak-spawn and hands it the whole environment as
        // arguments; under "C" flatpak-spawn refuses any value that is not
        // ASCII, the web process never connects, and GLib aborted the app
        // at launch (#437). C.UTF-8 is built into glibc and takes any UTF-8.
        std::env::set_var("LC_ALL", "C.UTF-8");
        unsafe { gettextrs::setlocale(LocaleCategory::LcAll, "C.UTF-8") };
    }
    // GNU gettext can ignore LANGUAGE even in C.UTF-8. Use a real
    // message locale to enable catalogue lookup, leaving date, number
    // and character handling alone. GTK would otherwise reset it.
    let Some(dir) = locale_dir() else { return };
    if missing || needs_message_locale(&requested) {
        if missing && !needs_message_locale(&requested)
            && std::env::var("LANGUAGE").unwrap_or_default().is_empty()
        {
            std::env::set_var("LANGUAGE", &requested);
        }
        if std::env::var("LANGUAGE").is_ok_and(|s| !s.is_empty()) {
            let usable = ["en_US.UTF-8", "en_GB.UTF-8", "ja_JP.UTF-8"]
                .iter()
                .any(|locale| {
                    // SAFETY: still in single-threaded startup, before GTK.
                    unsafe { gettextrs::setlocale(LocaleCategory::LcMessages, *locale) }.is_some()
                });
            if usable {
                gtk::disable_setlocale();
            } else {
                direct_language(DIRECT.get_or_init(|| dir));
                return;
            }
        }
    }
    let bound = gettextrs::bindtextdomain(DOMAIN, dir.clone())
        .and_then(|_| gettextrs::bind_textdomain_codeset(DOMAIN, "UTF-8"))
        .and_then(|_| gettextrs::textdomain(DOMAIN));
    match bound {
        Ok(_) => tracing::debug!("translations bound to {}", dir.display()),
        Err(e) => tracing::debug!("translations not bound: {e}"),
    }
}

/// What LANGUAGE was before this app set it, kept in the environment so a
/// restarted instance (which inherits the environment) can put it back:
/// otherwise a language once chosen followed the app through every
/// restart, even after the choice went back to the system's.
const LANGUAGE_ORIG: &str = "HYLKI_LANGUAGE_ORIG";

/// Point gettext at `code` ("" = the system's): restore the LANGUAGE the
/// session had, then set the choice over it.
pub(crate) fn apply_language(code: &str) {
    if let Some(orig) = std::env::var_os(LANGUAGE_ORIG) {
        if orig.is_empty() {
            std::env::remove_var("LANGUAGE");
        } else {
            std::env::set_var("LANGUAGE", orig);
        }
    } else {
        std::env::set_var(
            LANGUAGE_ORIG,
            std::env::var_os("LANGUAGE").unwrap_or_default(),
        );
    }
    if !code.is_empty() {
        std::env::set_var("LANGUAGE", code);
    }
    if let Some(dir) = DIRECT.get() {
        direct_language(dir);
    }
}

/// Where the catalogues live: an override for testing, the source tree's
/// own build (tools/build-locale.sh) when running uninstalled, the install
/// prefix beside the binary (/app in Flatpak, /usr for a package), then the
/// usual system prefixes. The first directory holding any of our
/// catalogues wins, so a source-tree run never falls back to a stale
/// system copy — and vice versa.
fn locale_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("HYLKI_LOCALEDIR") {
        candidates.push(PathBuf::from(dir));
    }
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("po/.build"));
    let prefix_dir = std::env::current_exe().ok().and_then(|exe| {
        exe.parent()
            .and_then(|p| p.parent())
            .map(|p| p.join("share/locale"))
    });
    if let Some(p) = &prefix_dir {
        candidates.push(p.clone());
    }
    candidates.push(PathBuf::from("/usr/local/share/locale"));
    candidates.push(PathBuf::from("/usr/share/locale"));
    candidates
        .iter()
        .find(|dir| has_catalogue(dir))
        .cloned()
        .or(prefix_dir)
}

/// Whether `dir/<lang>/LC_MESSAGES/hylki.mo` exists for any language.
fn has_catalogue(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|e| {
        e.path()
            .join("LC_MESSAGES")
            .join(format!("{DOMAIN}.mo"))
            .is_file()
    })
}

/// The translation of `s`, or `s` itself.
pub(crate) fn i18n(s: &str) -> String {
    if DIRECT.get().is_some() {
        return patois::t(s);
    }
    gettextrs::gettext(s)
}

/// The translation of `s` in `context`, for a word whose translation
/// depends on where it is used: German says "An" for a recipient's "To"
/// but "Bis" for the end of a time span (#734).
pub(crate) fn i18n_c(context: &str, s: &str) -> String {
    if DIRECT.get().is_some() {
        let key = format!("{context}\u{4}{s}");
        let translated = patois::t(&key);
        return if translated == key {
            s.to_owned()
        } else {
            translated
        };
    }
    gettextrs::pgettext(context, s)
}

/// The plural-aware translation: `singular` or `plural` in English, the
/// language's own form for `n` elsewhere.
pub(crate) fn ni18n(singular: &str, plural: &str, n: u32) -> String {
    if DIRECT.get().is_some() {
        return patois::nt(singular, plural, u64::from(n));
    }
    gettextrs::ngettext(singular, plural, n)
}

/// Translate, then fill `{name}` placeholders from `args`.
pub(crate) fn i18n_f(s: &str, args: &[(&str, &str)]) -> String {
    fill(i18n(s), args)
}

/// Plural-aware [`i18n_f`]; `{n}` is not filled in automatically, pass it.
pub(crate) fn ni18n_f(singular: &str, plural: &str, n: u32, args: &[(&str, &str)]) -> String {
    fill(ni18n(singular, plural, n), args)
}

/// Mark a string for extraction without translating it here — for
/// tables of literals whose entries are translated where they are shown.
pub(crate) const fn i18n_noop(s: &'static str) -> &'static str {
    s
}

pub(crate) fn fill(mut s: String, args: &[(&str, &str)]) -> String {
    for (name, value) in args {
        s = s.replace(&format!("{{{name}}}"), value);
    }
    s
}

/// Languages written right to left, by their ISO 639 code.
const RTL_LANGUAGES: &[&str] = &[
    "ar", "fa", "he", "iw", "ur", "ps", "ckb", "yi", "dv", "sd", "ug", "syr",
];

/// Whether a locale or LANGUAGE value ("fa_IR.UTF-8", "he:en", "ar")
/// names a right-to-left language first.
fn is_rtl_locale(value: &str) -> bool {
    let first = value
        .split(':')
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("");
    let lang = first.split(['_', '.', '@', '-']).next().unwrap_or("");
    RTL_LANGUAGES.iter().any(|l| lang.eq_ignore_ascii_case(l))
}

static RTL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Record the window's direction once GTK has settled it, for the parts of
/// the window drawn in HTML (the reader's message headers), which have no
/// widget to ask.
pub(crate) fn set_rtl(rtl: bool) {
    RTL.store(rtl, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the window is laid out right to left.
pub(crate) fn is_rtl() -> bool {
    RTL.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the interface language is right to left: the language chosen
/// in Settings, else the first one the session names.
pub(crate) fn ui_is_rtl() -> bool {
    let chosen = crate::config::load_language();
    if !chosen.is_empty() {
        return is_rtl_locale(&chosen);
    }
    locale_env(true)
        .find(|v| !v.trim().is_empty())
        .is_some_and(|v| is_rtl_locale(&v))
}

#[cfg(test)]
mod tests {
    use super::{fill, is_rtl_locale};

    #[test]
    fn fill_replaces_each_named_placeholder_in_turn() {
        let s = |t: &str| t.to_string();
        assert_eq!(
            fill(s("{n} of {total}"), &[("n", "3"), ("total", "9")]),
            "3 of 9"
        );
        // Every occurrence, and a name with no placeholder is harmless.
        assert_eq!(fill(s("{a}{a}"), &[("a", "x"), ("b", "y")]), "xx");
        // An unknown placeholder is left as it is.
        assert_eq!(fill(s("{a} {c}"), &[("a", "x")]), "x {c}");
        // Replacement is sequential: a value that carries a later
        // placeholder gets that one filled too.
        assert_eq!(fill(s("{a} {b}"), &[("a", "{b}"), ("b", "x")]), "x x");
        // An earlier placeholder in a later value is not revisited.
        assert_eq!(fill(s("{a} {b}"), &[("a", "x"), ("b", "{a}")]), "x {a}");
    }

    #[test]
    fn direct_catalogue_respects_language_order_and_english() {
        let available = |s: &str| matches!(s, "ja" | "pt_BR");
        assert_eq!(
            super::catalogue_language("xx:ja_JP.UTF-8:en", available),
            "ja"
        );
        assert_eq!(super::catalogue_language("pt_BR:ja", available), "pt_BR");
        assert_eq!(super::catalogue_language("en:ja", available), "en");
        assert_eq!(super::catalogue_language("C:ja", available), "en");
        assert_eq!(super::catalogue_language("../ja", |_| true), "en");
    }

    #[test]
    fn c_locales_need_a_message_locale_for_an_explicit_language() {
        for locale in ["", "C", "POSIX", "C.UTF-8", "C.utf8"] {
            assert!(super::needs_message_locale(locale), "{locale}");
        }
        for locale in ["ja_JP.UTF-8", "fr_FR", "en_US.utf8"] {
            assert!(!super::needs_message_locale(locale), "{locale}");
        }
    }

    #[test]
    fn rtl_locales() {
        for rtl in [
            "fa_IR.UTF-8",
            "fa",
            "ar",
            "ar_EG.UTF-8",
            "he:en",
            "ur_PK",
            "ckb_IQ",
            "sd@devanagari",
        ] {
            assert!(is_rtl_locale(rtl), "{rtl}");
        }
        for ltr in [
            "en_US",
            "en_US.UTF-8",
            "C",
            "C.UTF-8",
            "POSIX",
            "",
            "en:fa",
            "fr_FR",
            "fil_PH",
            "ha",
        ] {
            assert!(!is_rtl_locale(ltr), "{ltr}");
        }
    }
}
