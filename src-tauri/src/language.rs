use std::sync::RwLock;

use tauri::State;
use tokio::sync::Mutex;

use crate::tidal_api::TidalClient;
use crate::AppState;

pub const DEFAULT_LOCALE: &str = "en_US";

/// The user's languages in order of preference, read the way gettext does.
pub fn system_languages(get: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let var = |name: &str| get(name).filter(|v| !v.is_empty());
    let Some(locale) = var("LC_ALL")
        .or_else(|| var("LC_MESSAGES"))
        .or_else(|| var("LANG"))
    else {
        return vec![];
    };
    if matches!(locale.split('.').next(), Some("C" | "POSIX")) {
        return vec![];
    }
    let list = var("LANGUAGE").unwrap_or_default();
    list.split(':')
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .chain([locale.clone()])
        .collect()
}

/// The service rejects locales it doesn't know, so only these are ever sent.
pub fn tidal_locale(code: &str) -> &'static str {
    match code {
        "de" => "de_DE",
        "es" => "es_ES",
        "pt-BR" => "pt_BR",
        "pl" => "pl_PL",
        "fr" => "fr_FR",
        "it" => "it_IT",
        "sv" => "sv_SE",
        _ => DEFAULT_LOCALE,
    }
}

pub fn read_locale(locale: &RwLock<&'static str>) -> &'static str {
    *locale.read().unwrap_or_else(|p| p.into_inner())
}

/// `lookup` changes first: from then on cached pages come back in the new
/// language, and a page that isn't cached waits for the client behind us.
async fn switch_locale(
    lookup: &RwLock<&'static str>,
    client: &Mutex<TidalClient>,
    locale: &'static str,
) {
    {
        let mut current = lookup.write().unwrap_or_else(|p| p.into_inner());
        if *current == locale {
            return;
        }
        *current = locale;
    }
    let mut client = client.lock().await;
    // Re-read, so overlapping switches leave both on the last one.
    client.locale = read_locale(lookup);
}

#[tauri::command]
pub fn get_system_languages() -> Vec<String> {
    system_languages(|name| std::env::var(name).ok())
}

#[tauri::command]
pub async fn set_language(state: State<'_, AppState>, language: String) -> Result<(), ()> {
    switch_locale(&state.locale, &state.tidal_client, tidal_locale(&language)).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::{HostCaps, ProxyPlan};
    use crate::proxy_http::ProxiedHttp;
    use std::sync::Arc;

    fn languages(vars: &[(&str, &str)]) -> Vec<String> {
        system_languages(|name| {
            vars.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.to_string())
        })
    }

    #[test]
    fn language_list_comes_before_the_locale() {
        assert_eq!(
            languages(&[("LANGUAGE", "es_AR:es"), ("LANG", "es_AR.UTF-8")]),
            ["es_AR", "es", "es_AR.UTF-8"]
        );
    }

    #[test]
    fn language_list_is_ignored_under_the_c_locale() {
        for locale in ["C", "C.UTF-8", "POSIX"] {
            let vars = [("LC_ALL", locale), ("LANGUAGE", "de"), ("LANG", "de_DE")];
            assert!(languages(&vars).is_empty(), "{locale}");
        }
        assert!(languages(&[("LANGUAGE", "de")]).is_empty());
    }

    #[test]
    fn lc_all_beats_lc_messages_beats_lang() {
        let vars = [
            ("LANG", "de_DE"),
            ("LC_MESSAGES", "pl_PL"),
            ("LC_ALL", "sv_SE"),
        ];
        assert_eq!(languages(&vars), ["sv_SE"]);
        assert_eq!(languages(&vars[..2]), ["pl_PL"]);
        assert_eq!(languages(&vars[..1]), ["de_DE"]);
        assert_eq!(
            languages(&[("LC_ALL", ""), ("LANG", "de_DE")]),
            ["de_DE"],
            "an empty variable counts as unset"
        );
    }

    #[test]
    fn only_known_locales_are_sent() {
        let expected = [
            ("en", "en_US"),
            ("de", "de_DE"),
            ("es", "es_ES"),
            ("pt-BR", "pt_BR"),
            ("pl", "pl_PL"),
            ("fr", "fr_FR"),
            ("it", "it_IT"),
            ("sv", "sv_SE"),
            ("xx", "en_US"),
            ("system", "en_US"),
        ];
        for (code, locale) in expected {
            assert_eq!(tidal_locale(code), locale);
        }
    }

    #[tokio::test]
    async fn overlapping_switches_end_on_the_last_one() {
        let http = ProxiedHttp::from_plan(&ProxyPlan::Direct, &HostCaps::assume_all_present());
        let client = Arc::new(Mutex::new(TidalClient::new(http)));
        let lookup = Arc::new(RwLock::new(DEFAULT_LOCALE));

        let request = client.lock().await;
        let mut switches = vec![];
        for locale in ["pl_PL", "de_DE"] {
            let (lookup, client) = (lookup.clone(), client.clone());
            switches.push(tokio::spawn(async move {
                switch_locale(&lookup, &client, locale).await;
            }));
            tokio::task::yield_now().await;
        }
        assert_eq!(read_locale(&lookup), "de_DE", "lookups don't wait");
        assert_eq!(request.locale, "en_US");

        drop(request);
        for switch in switches {
            switch.await.unwrap();
        }
        assert_eq!(client.lock().await.locale, "de_DE");
    }
}
