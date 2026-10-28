use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    pub manifest: String,
    pub requirements: Vec<Requirement>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            manifest: "design-reviews.json".into(),
            requirements: Vec::new(),
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Requirement {
    pub id: String,
    pub topic: String,
    pub sources: Vec<String>,
    #[serde(default = "required")]
    pub required: bool,
    #[serde(default = "valid_days")]
    pub max_age_days: u32,
}
fn required() -> bool {
    true
}
fn valid_days() -> u32 {
    90
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Binding {
    pub algorithm: String,
    pub digest: String,
    pub files: Vec<File>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct File {
    pub path: String,
    pub digest: String,
    pub bytes: u64,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Manifest {
    pub schema_version: u32,
    pub rubric_digest: String,
    pub records: Vec<Record>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    pub requirement_id: String,
    pub topic: String,
    pub requirement_digest: String,
    pub binding: Binding,
    pub decision: Decision,
    pub reviewer: Reviewer,
    pub rationale: String,
    #[serde(deserialize_with = "required_nullable")]
    pub drafted_at: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub reviewed_at: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub observations: Vec<String>,
}
fn required_nullable<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer)
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Decision {
    PendingHuman,
    Accepted,
    NotApplicable,
    ChangesRequested,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reviewer {
    pub kind: ReviewerKind,
    pub identity: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ReviewerKind {
    Human,
    Ai,
    Synthetic,
}
