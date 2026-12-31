//! Embedded translation catalog loader with English as the fallback.

use open_audioctl_contract::LocaleCatalog;

pub use open_audioctl_driver_runtime::i18n::tr;

/// Build the driver's embedded [`LocaleCatalog`].
///
/// # Errors
///
/// Returns [`serde_json::Error`] if a compiled-in JSON catalog is malformed.
pub fn load_catalog() -> Result<LocaleCatalog, serde_json::Error> {
    let mut catalog = LocaleCatalog::new();
    catalog.insert_json("en", include_str!("../../i18n/en.json"))?;
    catalog.insert_json("ru", include_str!("../../i18n/ru.json"))?;
    catalog.insert_json("zh-CN", include_str!("../../i18n/zh-CN.json"))?;
    catalog.insert_json("zh-TW", include_str!("../../i18n/zh-TW.json"))?;
    catalog.insert_json("ja", include_str!("../../i18n/ja.json"))?;
    catalog.insert_json("ko", include_str!("../../i18n/ko.json"))?;
    catalog.insert_json("ar", include_str!("../../i18n/ar.json"))?;
    catalog.insert_json("es", include_str!("../../i18n/es.json"))?;
    catalog.insert_json("fr", include_str!("../../i18n/fr.json"))?;
    catalog.insert_json("de", include_str!("../../i18n/de.json"))?;
    catalog.insert_json("pt", include_str!("../../i18n/pt.json"))?;
    catalog.insert_json("it", include_str!("../../i18n/it.json"))?;
    catalog.insert_json("tr", include_str!("../../i18n/tr.json"))?;
    catalog.insert_json("pl", include_str!("../../i18n/pl.json"))?;
    catalog.insert_json("uk", include_str!("../../i18n/uk.json"))?;
    Ok(catalog)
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
            .expect("embedded catalogs must contain exact non-empty matching keys");

        let ru = catalog.for_locale(&Locale::parse("ru_RU.UTF-8"));
        assert_eq!(ru.locale_tag(), "ru");
        assert_eq!(
            tr(&ru, "section.firmware.title").expect("title"),
            "Прошивка"
        );

        for (locale, tag, title) in [
            ("zh_CN.UTF-8", "zh-CN", "固件"),
            ("zh_TW.UTF-8", "zh-TW", "韌體"),
            ("ja_JP.UTF-8", "ja", "ファームウェア"),
            ("ko_KR.UTF-8", "ko", "펌웨어"),
            ("ar_SA.UTF-8", "ar", "البرنامج الثابت"),
        ] {
            let strings = catalog.for_locale(&Locale::parse(locale));
            assert_eq!(strings.locale_tag(), tag, "{locale}");
            assert_eq!(
                tr(&strings, "section.firmware.title").expect("title"),
                title
            );
        }

        let en = catalog.for_locale(&Locale::parse("zz_ZZ"));
        assert_eq!(en.locale_tag(), "en");
        assert_eq!(
            tr(&en, "section.firmware.title").expect("title"),
            "Firmware"
        );
    }
}
