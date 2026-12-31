//! Embedded translation catalog loader (`en` baseline + `ru`) with strict key parity.

use open_audioctl_contract::LocaleCatalog;

pub use open_audioctl_driver_runtime::i18n::tr;

/// Build the driver's embedded [`LocaleCatalog`].
///
/// # Errors
///
/// Returns [`serde_json::Error`] if a compiled-in JSON catalog is malformed.
pub fn load_catalog() -> Result<LocaleCatalog, serde_json::Error> {
    open_audioctl_driver_runtime::i18n::load_catalog(
        include_str!("../../i18n/en.json"),
        include_str!("../../i18n/ru.json"),
    )
}

#[cfg(test)]
mod tests {
    use open_audioctl_contract::Locale;

    use super::*;

    #[test]
    fn embedded_catalogs_pass_strict_completeness_check() {
        let catalog = load_catalog().expect("embedded catalogs must parse");
        catalog
            .validate_completeness()
            .expect("en and ru catalogs must contain exact non-empty matching keys");

        let ru = catalog.for_locale(&Locale::parse("ru_RU.UTF-8"));
        assert_eq!(ru.locale_tag(), "ru");
        assert_eq!(
            tr(&ru, "section.firmware.title").expect("title"),
            "Прошивка"
        );

        let en = catalog.for_locale(&Locale::parse("zz_ZZ"));
        assert_eq!(en.locale_tag(), "en");
        assert_eq!(
            tr(&en, "section.firmware.title").expect("title"),
            "Firmware"
        );
    }
}
