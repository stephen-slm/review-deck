//! Flag rules: a port of `frontend/src/stores/flagStore.ts` and the aggregation in
//! `pages/FlaggedPRsPage.tsx`.
//!
//! Rules are stored as a JSON array under `flag_rules` and, per repository, under
//! `repo:<owner/name>:flag_rules`, in the TS shape
//! `{"id","enabled","type":"keyword"|"size","keyword"?,"sizeOp"?:"gt"|"lt"|"eq","sizeValue"?}`.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Result;
use crate::github::models::PullRequest;
use crate::storage::Db;

const GLOBAL_KEY: &str = "flag_rules";

fn repo_key(repo_id: &str) -> String {
    format!("repo:{repo_id}:flag_rules")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FlagRuleType {
    /// Case-insensitive match against title, body, branch and labels.
    Keyword,
    /// Compare total lines changed (additions + deletions).
    Size,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SizeOp {
    Gt,
    Lt,
    Eq,
}

impl SizeOp {
    pub fn symbol(self) -> &'static str {
        match self {
            SizeOp::Gt => ">",
            SizeOp::Lt => "<",
            SizeOp::Eq => "=",
        }
    }
}

/// A rule that flags matching PRs for attention.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlagRule {
    #[serde(default)]
    pub id: String,
    /// Missing means disabled, as `!rule.enabled` read it in TS.
    #[serde(default)]
    pub enabled: bool,
    #[serde(rename = "type")]
    pub kind: FlagRuleType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyword: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_op: Option<SizeOp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_value: Option<i64>,
}

/// A rule before it is given an ID (`Omit<FlagRule, "id">`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewFlagRule {
    pub enabled: bool,
    pub kind: FlagRuleType,
    pub keyword: Option<String>,
    pub size_op: Option<SizeOp>,
    pub size_value: Option<i64>,
}

impl NewFlagRule {
    pub fn keyword(keyword: &str) -> Self {
        Self {
            enabled: true,
            kind: FlagRuleType::Keyword,
            keyword: Some(keyword.to_string()),
            size_op: None,
            size_value: None,
        }
    }

    pub fn size(op: SizeOp, value: i64) -> Self {
        Self {
            enabled: true,
            kind: FlagRuleType::Size,
            keyword: None,
            size_op: Some(op),
            size_value: Some(value),
        }
    }
}

impl FlagRule {
    /// Whether this enabled rule matches `pr` (`matchesRule`).
    pub fn matches(&self, pr: &PullRequest) -> bool {
        if !self.enabled {
            return false;
        }
        match self.kind {
            FlagRuleType::Keyword => {
                let Some(keyword) = self.keyword.as_deref().filter(|k| !k.is_empty()) else {
                    return false;
                };
                let kw = keyword.to_lowercase();
                // Label names are joined with spaces, so a keyword can span two labels.
                let label_text = pr
                    .labels
                    .iter()
                    .map(|l| l.name.to_lowercase())
                    .collect::<Vec<_>>()
                    .join(" ");
                pr.title.to_lowercase().contains(&kw)
                    || pr.body.to_lowercase().contains(&kw)
                    || pr.head_ref.to_lowercase().contains(&kw)
                    || label_text.contains(&kw)
            }
            FlagRuleType::Size => {
                let (Some(op), Some(value)) = (self.size_op, self.size_value) else {
                    return false;
                };
                let total = pr.additions + pr.deletions;
                match op {
                    SizeOp::Gt => total > value,
                    SizeOp::Lt => total < value,
                    SizeOp::Eq => total == value,
                }
            }
        }
    }

    /// The reason shown for a match: `keyword: wip` or `size > 500`.
    pub fn reason(&self) -> String {
        match self.kind {
            FlagRuleType::Keyword => {
                format!(
                    "keyword: {}",
                    self.keyword.as_deref().unwrap_or("undefined")
                )
            }
            FlagRuleType::Size => {
                let op = self.size_op.unwrap_or(SizeOp::Eq).symbol();
                let value = self
                    .size_value
                    .map_or_else(|| "undefined".to_string(), |v| v.to_string());
                format!("size {op} {value}")
            }
        }
    }
}

/// Whether any enabled rule matches (`isFlagged`).
pub fn is_flagged(rules: &[FlagRule], pr: &PullRequest) -> bool {
    rules.iter().any(|r| r.matches(pr))
}

/// Reasons for every matching enabled rule, in rule order (`getFlagReasons`).
pub fn flag_reasons(rules: &[FlagRule], pr: &PullRequest) -> Vec<String> {
    rules
        .iter()
        .filter(|r| r.matches(pr))
        .map(FlagRule::reason)
        .collect()
}

/// The Flagged page list: the given lists concatenated, deduplicated by node ID (first
/// occurrence wins), keeping flagged PRs only. Pass review requests, direct review
/// requests and reviewed-by-me, in that order, as `FlaggedPRsPage` does.
pub fn flagged_prs(lists: &[&[PullRequest]], rules: &[FlagRule]) -> Vec<PullRequest> {
    let mut seen = HashSet::new();
    lists
        .iter()
        .flat_map(|l| l.iter())
        .filter(|pr| seen.insert(pr.node_id.clone()))
        .filter(|pr| is_flagged(rules, pr))
        .cloned()
        .collect()
}

/// Number of enabled rules (shown on the Flagged page).
pub fn enabled_rule_count(rules: &[FlagRule]) -> usize {
    rules.iter().filter(|r| r.enabled).count()
}

/// Loads and persists flag rules (the persistence half of `flagStore`). `repo_id` is
/// `owner/name`, or empty for the global rules.
pub struct FlagService<'a> {
    db: &'a Db,
}

impl<'a> FlagService<'a> {
    pub(super) fn new(db: &'a Db) -> Self {
        Self { db }
    }

    /// The rules for `repo_id`, falling back to the global rules. The first fallback is
    /// copied to the repo key so each repo then keeps its own rules (`loadRules`).
    /// Malformed entries are skipped here but kept in storage.
    pub fn load_rules(&self, repo_id: &str) -> Vec<FlagRule> {
        parse_rules(&self.load_raw(repo_id))
    }

    /// The stored array as raw JSON values, so entries this build cannot parse survive
    /// later writes (the TS store kept whatever `JSON.parse` returned).
    fn load_raw(&self, repo_id: &str) -> Vec<Value> {
        let read = |key: &str| self.db.get_setting(key).ok().flatten().unwrap_or_default();
        let mut raw = String::new();
        let mut used_fallback = false;
        if !repo_id.is_empty() {
            raw = read(&repo_key(repo_id));
        }
        if raw.is_empty() {
            used_fallback = true;
            raw = read(GLOBAL_KEY);
        }
        if raw.is_empty() {
            return Vec::new();
        }
        match serde_json::from_str::<Vec<Value>>(&raw) {
            Ok(values) => {
                if used_fallback && !repo_id.is_empty() {
                    let _ = self.db.set_setting(&repo_key(repo_id), &raw);
                }
                values
            }
            Err(_) => Vec::new(),
        }
    }

    /// Store rules under the repo key (when set) and the global key (`persistRules`).
    /// Write errors are ignored, as the TS store did.
    pub fn save_rules(&self, repo_id: &str, rules: &[FlagRule]) -> Result<()> {
        self.save_json(repo_id, &serde_json::to_string(rules)?);
        Ok(())
    }

    /// Store raw entries. Entries that are plain rules are written in the TS field order;
    /// others are written as parsed (`serde_json` sorts their keys).
    fn save_raw(&self, repo_id: &str, values: &[Value]) -> Result<Vec<FlagRule>> {
        let mut parts = Vec::with_capacity(values.len());
        for v in values {
            parts.push(match plain_rule(v) {
                Some(rule) => serde_json::to_string(&rule)?,
                None => serde_json::to_string(v)?,
            });
        }
        self.save_json(repo_id, &format!("[{}]", parts.join(",")));
        Ok(parse_rules(values))
    }

    fn save_json(&self, repo_id: &str, json: &str) {
        if !repo_id.is_empty() {
            let _ = self.db.set_setting(&repo_key(repo_id), json);
        }
        let _ = self.db.set_setting(GLOBAL_KEY, json);
    }

    /// Append a rule with a fresh ID and persist; returns the new rule list.
    pub fn add_rule(&self, repo_id: &str, rule: NewFlagRule) -> Result<Vec<FlagRule>> {
        let mut values = self.load_raw(repo_id);
        values.push(serde_json::to_value(FlagRule {
            id: generate_id(),
            enabled: rule.enabled,
            kind: rule.kind,
            keyword: rule.keyword,
            size_op: rule.size_op,
            size_value: rule.size_value,
        })?);
        self.save_raw(repo_id, &values)
    }

    pub fn remove_rule(&self, repo_id: &str, id: &str) -> Result<Vec<FlagRule>> {
        let mut values = self.load_raw(repo_id);
        values.retain(|v| v.get("id").and_then(Value::as_str) != Some(id));
        self.save_raw(repo_id, &values)
    }

    pub fn toggle_rule(&self, repo_id: &str, id: &str) -> Result<Vec<FlagRule>> {
        let mut values = self.load_raw(repo_id);
        for v in values.iter_mut().filter(|v| has_id(v, id)) {
            let enabled = v.get("enabled").is_some_and(truthy);
            v["enabled"] = Value::Bool(!enabled);
        }
        self.save_raw(repo_id, &values)
    }

    /// Apply `update` to the rule with `id` (`updateRule`) and persist. Fields this build
    /// does not know are kept, as the TS spread did; an unparseable entry is left as is.
    pub fn update_rule(
        &self,
        repo_id: &str,
        id: &str,
        update: impl FnOnce(&mut FlagRule),
    ) -> Result<Vec<FlagRule>> {
        let mut values = self.load_raw(repo_id);
        let found = values
            .iter_mut()
            .filter(|v| has_id(v, id))
            .find_map(|v| Some((serde_json::from_value::<FlagRule>(v.clone()).ok()?, v)));
        if let Some((mut rule, value)) = found {
            update(&mut rule);
            if let (Value::Object(target), Value::Object(fields)) =
                (value, serde_json::to_value(&rule)?)
            {
                for key in ["keyword", "sizeOp", "sizeValue"] {
                    target.remove(key);
                }
                target.extend(fields);
            }
        }
        self.save_raw(repo_id, &values)
    }
}

/// The entries that parse as rules, in order; malformed ones are skipped.
fn parse_rules(values: &[Value]) -> Vec<FlagRule> {
    values
        .iter()
        .filter_map(|v| serde_json::from_value(v.clone()).ok())
        .collect()
}

/// The rule in `v` if it parses and has no fields beyond the rule's own.
fn plain_rule(v: &Value) -> Option<FlagRule> {
    const KNOWN: [&str; 6] = ["id", "enabled", "type", "keyword", "sizeOp", "sizeValue"];
    let known = v.as_object()?.keys().all(|k| KNOWN.contains(&k.as_str()));
    known
        .then(|| serde_json::from_value(v.clone()).ok())
        .flatten()
}

fn has_id(v: &Value, id: &str) -> bool {
    v.get("id").and_then(Value::as_str) == Some(id)
}

/// JavaScript truthiness.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// A random version-4 UUID string, like `crypto.randomUUID()`.
fn generate_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::models::Label;

    fn pr() -> PullRequest {
        PullRequest {
            node_id: "PR_1".into(),
            title: "Add Payments retry".into(),
            body: "Fixes the WIP poller".into(),
            head_ref: "feat/hotfix-123".into(),
            labels: vec![
                Label {
                    name: "Needs".into(),
                    ..Default::default()
                },
                Label {
                    name: "Security".into(),
                    ..Default::default()
                },
            ],
            additions: 120,
            deletions: 30,
            ..Default::default()
        }
    }

    fn rule(new: NewFlagRule) -> FlagRule {
        FlagRule {
            id: "r".into(),
            enabled: new.enabled,
            kind: new.kind,
            keyword: new.keyword,
            size_op: new.size_op,
            size_value: new.size_value,
        }
    }

    #[test]
    fn keyword_rules_match_title_body_branch_and_labels() {
        let pr = pr();
        for (keyword, want) in [
            ("payments", true),  // title, case-insensitive
            ("wip", true),       // body
            ("HOTFIX", true),    // branch
            ("security", true),  // label
            ("needs sec", true), // spans the joined label text
            ("missing", false),
            ("", false), // empty keyword never matches
        ] {
            assert_eq!(
                rule(NewFlagRule::keyword(keyword)).matches(&pr),
                want,
                "{keyword:?}"
            );
        }
        let mut disabled = rule(NewFlagRule::keyword("payments"));
        disabled.enabled = false;
        assert!(!disabled.matches(&pr));
    }

    #[test]
    fn size_rules_compare_total_lines() {
        let pr = pr(); // 150 lines
        for (op, value, want) in [
            (SizeOp::Gt, 149, true),
            (SizeOp::Gt, 150, false),
            (SizeOp::Lt, 151, true),
            (SizeOp::Lt, 150, false),
            (SizeOp::Eq, 150, true),
            (SizeOp::Eq, 151, false),
        ] {
            assert_eq!(
                rule(NewFlagRule::size(op, value)).matches(&pr),
                want,
                "{op:?} {value}"
            );
        }
        let mut incomplete = rule(NewFlagRule::size(SizeOp::Gt, 1));
        incomplete.size_value = None;
        assert!(!incomplete.matches(&pr));
    }

    #[test]
    fn reasons_list_matching_rules_in_order() {
        let rules = vec![
            rule(NewFlagRule::size(SizeOp::Gt, 100)),
            rule(NewFlagRule::keyword("nomatch")),
            rule(NewFlagRule::keyword("wip")),
            rule(NewFlagRule::size(SizeOp::Lt, 1000)),
            rule(NewFlagRule::size(SizeOp::Eq, 150)),
        ];
        assert!(is_flagged(&rules, &pr()));
        assert_eq!(
            flag_reasons(&rules, &pr()),
            ["size > 100", "keyword: wip", "size < 1000", "size = 150"]
        );
        assert!(!is_flagged(&rules[1..2], &pr()));
    }

    #[test]
    fn flagged_prs_dedupe_and_filter() {
        let a = pr();
        let mut b = pr();
        b.node_id = "PR_2".into();
        b.title = "other".into();
        b.body = String::new();
        b.head_ref = String::new();
        b.labels.clear();
        let rules = vec![rule(NewFlagRule::keyword("payments"))];
        let first = [a.clone(), b.clone()];
        let flagged = flagged_prs(&[&first, std::slice::from_ref(&a), &[b]], &rules);
        assert_eq!(flagged.len(), 1);
        assert_eq!(flagged[0].node_id, "PR_1");
    }

    #[test]
    fn json_shape_matches_ts() {
        let rules = vec![
            FlagRule {
                id: "1".into(),
                ..rule(NewFlagRule::keyword("wip"))
            },
            FlagRule {
                id: "2".into(),
                ..rule(NewFlagRule::size(SizeOp::Gt, 500))
            },
        ];
        let json = serde_json::to_string(&rules).unwrap();
        assert_eq!(
            json,
            r#"[{"id":"1","enabled":true,"type":"keyword","keyword":"wip"},{"id":"2","enabled":true,"type":"size","sizeOp":"gt","sizeValue":500}]"#
        );
        let back: Vec<FlagRule> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, rules);
    }

    #[test]
    fn rules_persist_per_repo_with_global_fallback() {
        let db = Db::open_in_memory().unwrap();
        db.migrate().unwrap();
        let flags = FlagService::new(&db);
        assert!(flags.load_rules("").is_empty());

        let rules = flags.add_rule("", NewFlagRule::keyword("wip")).unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].id.len(), 36);
        assert_eq!(&rules[0].id[14..15], "4");

        // A repo without its own rules falls back to global and materialises a copy.
        let repo_rules = flags.load_rules("acme/api");
        assert_eq!(repo_rules, rules);
        assert!(
            db.get_setting("repo:acme/api:flag_rules")
                .unwrap()
                .is_some()
        );

        let id = rules[0].id.clone();
        let toggled = flags.toggle_rule("acme/api", &id).unwrap();
        assert!(!toggled[0].enabled);
        // Saving writes both the repo key and the global key.
        assert!(!flags.load_rules("").first().unwrap().enabled);

        let removed = flags.remove_rule("acme/api", &id).unwrap();
        assert!(removed.is_empty());

        // Malformed entries are skipped when reading and kept when writing.
        db.set_setting(
            GLOBAL_KEY,
            r#"[{"id":"x","enabled":true,"type":"future"},{"id":"k","enabled":false,"type":"keyword","keyword":"wip","color":"red"}]"#,
        )
        .unwrap();
        let rules = flags.load_rules("");
        assert_eq!(rules.len(), 1);
        let rules = flags.toggle_rule("", "k").unwrap();
        assert!(rules[0].enabled);
        let rules = flags
            .update_rule("", "k", |r| r.keyword = Some("draft".into()))
            .unwrap();
        assert_eq!(rules[0].keyword.as_deref(), Some("draft"));
        let rules = flags
            .add_rule("", NewFlagRule::size(SizeOp::Gt, 9))
            .unwrap();
        assert_eq!(rules.len(), 2);
        let stored = db.get_setting(GLOBAL_KEY).unwrap().unwrap();
        // Compare parsed values: key order depends on serde_json's `preserve_order`
        // feature, which gpui enables in workspace builds.
        let parsed: Vec<Value> = serde_json::from_str(&stored).unwrap();
        assert_eq!(
            parsed[0],
            serde_json::json!({"enabled": true, "id": "x", "type": "future"}),
            "{stored}"
        );
        assert!(
            stored.contains(r#""color":"red""#),
            "unknown fields survive: {stored}"
        );
        let removed = flags.remove_rule("", "k").unwrap();
        assert_eq!(removed.len(), 1);
        db.set_setting(GLOBAL_KEY, "not json").unwrap();
        assert!(flags.load_rules("").is_empty());
        assert_ne!(generate_id(), generate_id());
    }
}
