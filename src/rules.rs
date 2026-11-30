//! Auto-review on top of Hermes approvals.
//!
//! Hermes decides *which* actions need a human (its dangerous-command detection, or its
//! model-based "smart" approvals); Crew decides what to do with each request:
//! * Auto-review off → allow everything (Hermes runs with approvals off as well);
//! * an **Ask first** rule matches → always show the card (Ask first wins over Allow);
//! * an **Allow automatically** rule matches → answer "once" without asking;
//! * otherwise → show an approval card.
//!
//! Rules are plain words ("git push to the staging branch") matched by keywords, or a glob with
//! `*` matched against the command.

use regex::Regex;

use crate::store::{Rule, RuleKind};

#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    Allow { rule: Option<String> },
    Ask { rule: Option<String> },
}

const STOP: &[&str] = &[
    "a",
    "an",
    "the",
    "to",
    "of",
    "on",
    "in",
    "for",
    "any",
    "all",
    "and",
    "or",
    "with",
    "my",
    "me",
    "allow",
    "always",
    "ask",
    "first",
    "automatically",
    "before",
    "running",
    "run",
    "runs",
    "command",
    "commands",
    "when",
    "it",
    "is",
    "be",
    "that",
    "this",
    "please",
    "let",
    "bots",
    "bot",
    "action",
    "actions",
    "anything",
    "everything",
    "things",
    "thing",
    "stuff",
    "touching",
    "never",
    "something",
    "using",
    "doing",
];

/// Crude stemming so "deleting" matches "delete" and "pushes" matches "push".
fn stem(w: &str) -> &str {
    for suf in ["ing", "es", "ed", "s", "e"] {
        if w.len() > suf.len() + 2
            && let Some(s) = w.strip_suffix(suf)
        {
            return s;
        }
    }
    w
}

fn keywords(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| c.is_whitespace() || c == ',' || c == '"' || c == '\'' || c == '`')
        .map(|w| w.trim_matches(|c: char| c == '.' || c == ':' || c == ';' || c == '(' || c == ')'))
        .filter(|w| !w.is_empty() && !STOP.contains(w))
        .map(String::from)
        .collect()
}

fn glob_to_regex(g: &str) -> Option<Regex> {
    let mut re = String::from("(?i)^");
    for c in g.trim().chars() {
        match c {
            '*' => re.push_str(".*"),
            '?' => re.push('.'),
            c => re.push_str(&regex::escape(&c.to_string())),
        }
    }
    re.push('$');
    Regex::new(&re).ok()
}

/// Does a rule cover this action?
pub fn rule_matches(rule: &str, command: &str, description: &str) -> bool {
    let rule = rule.trim();
    if rule.is_empty() {
        return false;
    }
    if rule.contains('*') {
        return glob_to_regex(rule).is_some_and(|r| r.is_match(command.trim()));
    }
    if rule.eq_ignore_ascii_case(command.trim()) {
        return true;
    }
    let hay = format!("{} {}", command, description).to_lowercase();
    let hay_words: Vec<String> = keywords(&hay);
    let kws = keywords(rule);
    !kws.is_empty() && kws.iter().all(|k| keyword_hit(k, &hay, &hay_words))
}

fn keyword_hit(k: &str, hay: &str, hay_words: &[String]) -> bool {
    hay_words.iter().any(|h| h == k || stem(h) == stem(k)) || (k.len() >= 3 && hay.contains(k))
}

/// Ask-first rules err on the side of asking: any significant keyword is enough.
pub fn ask_rule_matches(rule: &str, command: &str, description: &str) -> bool {
    if rule.contains('*') || rule.trim().eq_ignore_ascii_case(command.trim()) {
        return rule_matches(rule, command, description);
    }
    let hay = format!("{} {}", command, description).to_lowercase();
    let hay_words: Vec<String> = keywords(&hay);
    keywords(rule).iter().filter(|k| k.len() >= 4).any(|k| keyword_hit(k, &hay, &hay_words))
}

pub fn decide(auto_review: bool, rules: &[Rule], command: &str, description: &str) -> Decision {
    if !auto_review {
        return Decision::Allow { rule: None };
    }
    if let Some(r) = rules.iter().find(|r| r.kind == RuleKind::AskFirst && ask_rule_matches(&r.text, command, description)) {
        return Decision::Ask { rule: Some(r.text.clone()) };
    }
    if let Some(r) = rules.iter().find(|r| r.kind == RuleKind::Allow && rule_matches(&r.text, command, description)) {
        return Decision::Allow { rule: Some(r.text.clone()) };
    }
    Decision::Ask { rule: None }
}

/// The warnings an approval card carries.
pub fn warnings(command: &str, description: &str) -> Vec<&'static str> {
    let c = format!(" {} {} ", command.to_lowercase(), description.to_lowercase());
    let has = |pats: &[&str]| pats.iter().any(|p| c.contains(p));
    let mut w = vec![];
    if has(&[
        " rm ",
        "rm -",
        "rmdir",
        "delete",
        "drop table",
        "drop database",
        "truncate",
        "mkfs",
        " dd ",
        "shred",
        "--force",
        "reset --hard",
        "wipe",
        "format ",
    ]) {
        w.push("This can't be undone");
    }
    if has(&[
        "chmod",
        "chown",
        "sudo",
        "passwd",
        "sudoers",
        "ssh-keygen",
        "authorized_keys",
        "iptables",
        "ufw ",
        "gpg ",
        "security",
        "credential",
        "permission",
    ]) {
        w.push("This changes sign-in or security settings");
    }
    if has(&[
        "curl ", "wget ", "scp ", "rsync ", "sendmail", " mail ", " nc ", "netcat", "git push", "upload", "ftp", "http://", "https://",
        "send ",
    ]) {
        w.push("This shares your data outside this chat");
    }
    w
}

/// A one-sentence summary for the card header.
pub fn summarize(command: &str, description: &str) -> String {
    let cmd = command.lines().next().unwrap_or("").trim();
    let short: String = cmd.chars().take(80).collect();
    let ell = if cmd.chars().count() > 80 { "…" } else { "" };
    if description.trim().is_empty() { format!("Run `{short}{ell}`") } else { format!("Run `{short}{ell}` ({})", description.trim()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn rule(kind: RuleKind, t: &str) -> Rule {
        Rule { id: 0, kind, text: t.into(), created_at: Utc::now() }
    }

    #[test]
    fn keyword_and_glob_rules() {
        assert!(rule_matches("git push to staging", "git push origin staging", ""));
        assert!(!rule_matches("git push to staging", "git push origin main", ""));
        assert!(rule_matches("rm -rf /tmp/zzz", "rm -rf /tmp/zzz", "delete in root path"));
        assert!(rule_matches("deleting in /tmp", "rm -rf /tmp/build", "delete in root path"));
        assert!(!rule_matches("deleting files in /tmp", "rm -rf /tmp/build", "delete in root path"), "allow rules need every keyword");
        assert!(ask_rule_matches("never delete the production database", "rm -rf /srv/db", "delete in root path"), "ask rules need one");
        assert!(!ask_rule_matches("anything touching /tmp/keep", "rm -rf /tmp/cache", ""));
        assert!(rule_matches("rm -rf /tmp/*", "rm -rf /tmp/cache", ""));
        assert!(!rule_matches("rm -rf /tmp/*", "rm -rf /home/me", ""));
        assert!(!rule_matches("allow", "anything", ""), "a rule of only stop-words matches nothing");
        assert!(!rule_matches("", "x", ""));
    }

    #[test]
    fn ask_first_wins_and_auto_review_off() {
        let rules = vec![rule(RuleKind::Allow, "rm -rf /tmp/*"), rule(RuleKind::AskFirst, "anything touching /tmp/keep")];
        assert_eq!(decide(true, &rules, "rm -rf /tmp/cache", ""), Decision::Allow { rule: Some("rm -rf /tmp/*".into()) });
        assert_eq!(decide(true, &rules, "rm -rf /tmp/keep", ""), Decision::Ask { rule: Some("anything touching /tmp/keep".into()) });
        assert_eq!(decide(true, &rules, "sudo reboot", ""), Decision::Ask { rule: None });
        assert_eq!(decide(false, &rules, "sudo reboot", ""), Decision::Allow { rule: None });
    }

    #[test]
    fn card_warnings() {
        assert_eq!(warnings("rm -rf build", "delete in root path"), vec!["This can't be undone"]);
        assert!(warnings("sudo chmod 777 /etc", "").contains(&"This changes sign-in or security settings"));
        assert!(warnings("curl -X POST https://x.io -d @data.json", "").contains(&"This shares your data outside this chat"));
        assert!(warnings("ls", "").is_empty());
        assert_eq!(summarize("ls -la", ""), "Run `ls -la`");
        assert!(summarize(&"x".repeat(200), "big").ends_with("…` (big)"));
    }
}
