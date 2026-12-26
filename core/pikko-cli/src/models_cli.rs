//! `pikko models`: the screen-reading models and the image-capable list.

use pikko_agent::model::OPENROUTER_KEY;
use pikko_agent::models_cmd::{
    ReqwestGet, default_models_file, list_image_models, parse_key, read_models, set_model,
};
use pikko_agent::secrets::SecretStore;
use pikko_agent::text::strip_control;

fn key_present() -> bool {
    #[cfg(target_os = "macos")]
    let store = pikko_agent::secrets::MacKeychainStore;
    #[cfg(target_os = "linux")]
    let store = pikko_agent::secrets::KeyringStore;
    store
        .get(OPENROUTER_KEY)
        .is_some_and(|k| !k.trim().is_empty())
}

/// A model's price as a person would compare it. The list gives dollars for
/// one token ("0.00000015"); this says dollars for a million of them.
fn price_words(per_token: &str) -> String {
    let Some(per_token) = per_token
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|p| p.is_finite() && *p >= 0.0)
    else {
        return "price not known".into();
    };
    let per_million = per_token * 1_000_000.0;
    if !per_million.is_finite() {
        return "price not known".into();
    }
    if per_million == 0.0 {
        "free".into()
    } else if per_million < 0.005 {
        "under $0.01 per million tokens".into()
    } else if (per_million - per_million.round()).abs() < 0.005 {
        format!("${} per million tokens", per_million.round())
    } else {
        format!("${per_million:.2} per million tokens")
    }
}

pub fn show() -> u8 {
    let Some(file) = default_models_file() else {
        eprintln!("I couldn't find your home folder.");
        return 1;
    };
    let models = match read_models(&file) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    match &models.cloud_vision_model {
        Some(m) => println!("cloud_vision_model  {}", strip_control(m, false)),
        None => println!(
            "cloud_vision_model  not chosen yet (choose with: pikko models set cloud_vision_model <id>)"
        ),
    }
    match &models.local_agent_model {
        Some(m) => println!("local_agent_model   {}", strip_control(m, false)),
        None => println!(
            "local_agent_model   not chosen yet (choose with: pikko models set local_agent_model <id>)"
        ),
    }
    if !key_present() {
        println!("Add your OpenRouter key in Settings to see which models can read images.");
        return 0;
    }
    let list = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(list_image_models(&ReqwestGet, true)),
        Err(_) => Vec::new(),
    };
    if list.is_empty() {
        eprintln!("I couldn't reach OpenRouter.");
        return 0;
    }
    println!("Models that can read images:");
    for m in list {
        println!(
            "  {}  {}  {}",
            strip_control(&m.id, false),
            strip_control(&m.name, false),
            price_words(&m.prompt_price)
        );
    }
    0
}

pub fn set(key: &str, id: &str) -> u8 {
    let key = match parse_key(key) {
        Ok(k) => k,
        Err(e) => {
            println!("{e}");
            return 2;
        }
    };
    let Some(file) = default_models_file() else {
        eprintln!("I couldn't find your home folder.");
        return 1;
    };
    match set_model(&file, key, id) {
        Ok(()) => {
            println!("Okay, {} is now {}.", key.name(), strip_control(id, false));
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::price_words;

    #[test]
    fn prices_read_per_million_tokens() {
        for (given, said) in [
            ("0.00000015", "$0.15 per million tokens"),
            ("0.000003", "$3 per million tokens"),
            ("0.0000025", "$2.50 per million tokens"),
            ("0.000015", "$15 per million tokens"),
            ("0.000000001", "under $0.01 per million tokens"),
            ("0", "free"),
            ("0.0", "free"),
            ("", "price not known"),
            ("abc", "price not known"),
            ("-1", "price not known"),
            ("NaN", "price not known"),
            ("inf", "price not known"),
            ("1e303", "price not known"),
        ] {
            assert_eq!(price_words(given), said, "price {given:?}");
        }
    }
}
