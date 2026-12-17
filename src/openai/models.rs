use crate::reader::{Means, Model};
use std::cmp::Reverse;

const DOCUMENTED: [(&str, &str); 4] = [("gpt-6.2-sol", "GPT-6.2 Sol"), ("gpt-6.3-astra", "GPT-6.3 Astra"), ("gpt-6.1-terra", "GPT-6.1 Terra"), ("gpt-6-luna", "GPT-6 Luna")];
const TIERS: [&str; 3] = ["sol", "terra", ""];
const APART: [&str; 21] = [
    "audio", "babbage", "chat", "codex", "dall", "davinci", "embedding", "image", "instruct", "live", "moderation", "oss", "pro", "realtime", "research", "search", "sora", "transcribe", "translate",
    "tts", "whisper",
];
const OLDEST: u32 = 5;

struct Version<'a> {
    number: (u32, u32),
    tier: &'a str,
}

fn version(slug: &str) -> Option<Version<'_>> {
    let rest = slug.strip_prefix("gpt-")?;
    let (number, tier) = rest.split_once('-').unwrap_or((rest, ""));
    let (major, minor) = number.split_once('.').unwrap_or((number, "0"));
    Some(Version { number: (major.parse().ok()?, minor.parse().ok()?), tier })
}

fn dated(slug: &str) -> bool {
    slug.split('-').any(|part| part.len() == 4 && part.starts_with("20") && part.bytes().all(|byte| byte.is_ascii_digit()))
}

fn apart(slug: &str) -> bool {
    slug.split('-').any(|part| APART.contains(&part))
}

fn writes(slug: &str) -> bool {
    !apart(slug) && !dated(slug) && version(slug).is_some_and(|version| version.number.0 >= OLDEST)
}

pub(super) fn documented() -> Vec<Model> {
    DOCUMENTED.iter().map(|(slug, name)| Model { slug: (*slug).to_owned(), name: (*name).to_owned() }).collect()
}

pub(super) fn offered(means: Means, listed: &[Model]) -> Vec<Model> {
    if means == Means::Plan {
        return listed.to_vec();
    }
    let mut fit: Vec<Model> = listed.iter().filter(|model| writes(&model.slug)).cloned().collect();
    if fit.is_empty() {
        return listed.iter().filter(|model| !apart(&model.slug)).cloned().collect();
    }
    let place = |tier: &str| TIERS.iter().position(|known| *known == tier).unwrap_or(TIERS.len());
    fit.sort_by_key(|model| version(&model.slug).map(|version| (Reverse(version.number), place(version.tier), version.tier.to_owned())));
    fit
}

pub(super) fn suggested(models: &[Model]) -> Option<&Model> {
    let newest = |tier: &str| {
        let known = models.iter().filter_map(|model| Some((version(&model.slug).filter(|version| version.tier == tier)?.number, model)));
        known.max_by_key(|(number, _)| *number).map(|(_, model)| model)
    };
    TIERS.iter().find_map(|tier| newest(tier)).or(models.first())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(slugs: &[&str]) -> Vec<Model> {
        slugs.iter().map(|slug| Model { slug: (*slug).to_owned(), name: (*slug).to_owned() }).collect()
    }

    fn slugs(models: &[Model]) -> Vec<&str> {
        models.iter().map(|model| model.slug.as_str()).collect()
    }

    #[test]
    fn a_key_is_offered_the_models_that_write_text_newest_first() {
        let listed = named(&[
            "text-embedding-3-large",
            "gpt-4o",
            "gpt-5.5",
            "gpt-6-luna",
            "gpt-6.2-sol-2026-10-01",
            "gpt-6.1-sol",
            "gpt-6.2-sol",
            "gpt-6.2-sol-codex",
            "gpt-5.5-pro",
            "gpt-5-pro",
            "gpt-realtime-2",
            "gpt-6-image",
            "gpt-5.4-mini",
            "gpt-6.1-terra",
            "whisper-1",
            "chat-latest",
            "gpt-oss-120b",
        ]);
        assert_eq!(slugs(&offered(Means::Key, &listed)), ["gpt-6.2-sol", "gpt-6.1-sol", "gpt-6.1-terra", "gpt-6-luna", "gpt-5.5", "gpt-5.4-mini"]);
        let odd = named(&["text-embedding-3-large", "house-model", "whisper-1", "gpt-4o", "o3-pro", "gpt-4o-mini", "dall-e-3"]);
        assert_eq!(slugs(&offered(Means::Key, &odd)), ["house-model", "gpt-4o", "gpt-4o-mini"], "a list without a known model keeps whatever may write");
        assert_eq!(offered(Means::Key, &named(&["text-embedding-3-large", "gpt-realtime-2"])), []);
        assert_eq!(offered(Means::Plan, &listed), listed, "the list of a plan is already the one to show");
    }

    #[test]
    fn the_newest_everyday_model_is_suggested() {
        let suggestion = |slugs: &[&str]| suggested(&named(slugs)).map(|model| model.slug.clone());
        assert_eq!(suggestion(&["gpt-6.3-astra", "gpt-6.1-sol", "gpt-6.10-sol", "gpt-6.2-sol"]).as_deref(), Some("gpt-6.10-sol"));
        assert_eq!(suggestion(&["gpt-6.3-astra", "gpt-6.1-terra", "gpt-5.5"]).as_deref(), Some("gpt-6.1-terra"));
        assert_eq!(suggestion(&["gpt-6.3-astra", "gpt-5.4", "gpt-5.5"]).as_deref(), Some("gpt-5.5"));
        assert_eq!(suggestion(&["house-model", "gpt-x"]).as_deref(), Some("house-model"));
        assert_eq!(suggestion(&[]), None);
        assert_eq!(suggested(&documented()).map(|model| model.name.as_str()), Some("GPT-6.2 Sol"));
    }
}
