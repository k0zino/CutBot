use crate::domain::StylePreset;

pub fn presets() -> Vec<StylePreset> {
    [
        include_str!("../presets/minecraft-fast.json"),
        include_str!("../presets/clean-explainer.json"),
        include_str!("../presets/cinematic.json"),
    ]
    .into_iter()
    .map(|source| serde_json::from_str::<StylePreset>(source).expect("valid bundled preset"))
    .collect()
}
