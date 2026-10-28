use serde_json::{Value, json};
fn topics() -> Vec<String> {
    super::rubric()["topics"]
        .as_object()
        .map(|topics| topics.keys().cloned().collect())
        .unwrap_or_default()
}
pub(super) fn config() -> Value {
    json!({"type":"object","additionalProperties":false,"properties":{
        "manifest":{"type":"string","default":"design-reviews.json"},
        "requirements":{"type":"array","maxItems":128,"items":{"type":"object","required":["id","topic","sources"],"additionalProperties":false,
            "properties":{"id":{"type":"string","minLength":1},"topic":{"enum":topics()},"sources":{"type":"array","minItems":1,"items":{"type":"string","minLength":1}},"required":{"type":"boolean","default":true},"max_age_days":{"type":"integer","minimum":1,"maximum":365,"default":90}}}}
    }})
}
pub(super) fn manifest() -> Value {
    let timestamp = json!({"type":["string","null"],"format":"date-time"});
    json!({"$schema":"https://json-schema.org/draft/2020-12/schema","title":"Source-linked human design review records v1",
        "description":"Declared identity is not authenticated. AI drafts are pending-human, never approval. Scope applicability is configured, not universal. Binding digests are freshness, not cryptographic attestation.",
        "type":"object","required":["schema_version","rubric_digest","records"],"additionalProperties":false,
        "properties":{"schema_version":{"const":1},"rubric_digest":{"type":"string"},"records":{"type":"array","maxItems":512,"items":{"$ref":"#/$defs/record"}}},
        "$defs":{
            "binding":{"type":"object","required":["algorithm","digest","files"],"additionalProperties":false,"properties":{
                "algorithm":{"const":super::binding::ALGORITHM,"description":"RQLens FNV-1a freshness variant: seed 1469598103934665603, multiplier 1099511628211; UTF-8 file digests and sorted path/file-record JSON digest. Not cryptographic and not the standard-offset public helper hash."},"digest":{"type":"string","pattern":"^[0-9a-f]{16}$"},"files":{"type":"array","minItems":1,"maxItems":512,"items":{"type":"object","required":["path","digest","bytes"],"additionalProperties":false,"properties":{"path":{"type":"string"},"digest":{"type":"string"},"bytes":{"type":"integer","minimum":0}}}}}},
            "record":{"type":"object","required":["requirement_id","topic","requirement_digest","binding","decision","reviewer","rationale","drafted_at","reviewed_at","expires_at"],"additionalProperties":false,
                "properties":{"requirement_id":{"type":"string","minLength":1},"topic":{"enum":topics()},"requirement_digest":{"type":"string"},"binding":{"$ref":"#/$defs/binding"},
                    "decision":{"enum":["pending-human","accepted","not-applicable","changes-requested"]},"reviewer":{"type":"object","required":["kind","identity"],"additionalProperties":false,"properties":{"kind":{"enum":["human","ai","synthetic"]},"identity":{"type":"string","minLength":1}}},
                    "rationale":{"type":"string"},"drafted_at":timestamp,"reviewed_at":timestamp,"expires_at":timestamp,"observations":{"type":"array","items":{"type":"string"}}},
                "allOf":[{"if":{"properties":{"decision":{"enum":["accepted","not-applicable"]}},"required":["decision"]},"then":{"properties":{"reviewer":{"properties":{"kind":{"const":"human"}}},"rationale":{"minLength":80},"reviewed_at":{"type":"string","format":"date-time"},"expires_at":{"type":"string","format":"date-time"}}}}]
            }
        }
    })
}
