//! Tests for the speech glossary.

use super::{glossary, hotwords};

#[test]
fn hotwords_keep_whole_phrases_in_order_and_strip_hotword_syntax() {
    let g = Glossary {
        names: vec![
            "Kiran Rao".into(),
            "Ines/Okafor:#1.5 @team".into(),
            "Line\nBreak\u{0}Here".into(),
            "kiran rao".into(),
            " : / # ".into(),
            "One Two Three Four Five".into(),
            "A".repeat(41),
        ],
        terms: vec!["Kafka".into()],
        fixes: vec![("k eight s".into(), "k8s".into())],
    };
    assert_eq!(
        hotwords(&g),
        [
            "Kiran Rao",
            "Ines Okafor 1.5 team",
            "Line Break Here",
            "k8s",
            "Kafka"
        ]
    );
    assert!(hotwords(&Glossary::default()).is_empty());
    let many = Glossary {
        names: (0..60).map(|k| format!("Name{k}")).collect(),
        ..Default::default()
    };
    assert_eq!(hotwords(&many).len(), 40);
}
use crate::ai::glossary::Glossary;

#[test]
fn orders_names_fixes_terms_and_caps_length() {
    let g = Glossary {
        names: vec!["Kiran Rao".into()],
        terms: vec!["Kafka".into(), "k8s".into()],
        fixes: vec![("cafe ka".into(), "Kafka".into())],
    };
    assert_eq!(glossary(&g), "Kiran Rao Kafka k8s");
    let long = Glossary {
        terms: (0..100).map(|i| format!("Term{i}")).collect(),
        ..Glossary::default()
    };
    assert!(glossary(&long).len() <= 200);
    assert_eq!(glossary(&Glossary::default()), "");
}
