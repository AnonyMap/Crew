//! Who answers in a group chat.
//!
//! Grok Bot's rules: `@Bot` directs a message to one bot, mentioning several asks all of them,
//! `@everyone` asks everyone, and an unaddressed message lets the bots decide. Crew decides
//! unaddressed messages with one small model call over the roster when a provider is set up,
//! otherwise by matching the message against each bot's job; if neither picks anyone, every
//! member gets the turn and may answer `PASS`.

use std::collections::HashSet;

use crate::store::{Bot, BotId};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mentions {
    pub bots: Vec<BotId>,
    pub everyone: bool,
}

fn boundary_after(text: &str, end: usize) -> bool {
    text[end..].chars().next().is_none_or(|c| !(c.is_alphanumeric() || c == '-' || c == '_'))
}

/// `@slug`, `@Name` (case-insensitive, multi-word names too), `@everyone` / `@all`.
pub fn parse_mentions(text: &str, bots: &[Bot]) -> Mentions {
    let lower = text.to_lowercase();
    let mut m = Mentions::default();
    for (i, _) in lower.match_indices('@') {
        let rest = &lower[i + 1..];
        if (rest.starts_with("everyone") && boundary_after(&lower, i + 9)) || (rest.starts_with("all") && boundary_after(&lower, i + 4)) {
            m.everyone = true;
            continue;
        }
        // Longest name/slug that matches here wins ("@ops lead" over "@ops").
        let mut best: Option<(usize, BotId)> = None;
        for b in bots {
            for cand in [b.slug.to_lowercase(), b.name.to_lowercase()] {
                if !cand.is_empty()
                    && rest.starts_with(&cand)
                    && boundary_after(&lower, i + 1 + cand.len())
                    && best.is_none_or(|(l, _)| cand.len() > l)
                {
                    best = Some((cand.len(), b.id));
                }
            }
        }
        if let Some((_, id)) = best
            && !m.bots.contains(&id)
        {
            m.bots.push(id);
        }
    }
    m
}

const STOP: &[&str] = &[
    "the", "and", "for", "you", "your", "with", "that", "this", "can", "please", "about", "what", "when", "from", "have", "need", "into",
    "just", "also", "some", "they", "them", "are", "our", "out", "all", "any", "who", "how", "why", "get", "let", "make", "today", "bot",
    "bots", "help", "job", "work", "user", "users", "things", "keep",
];

fn words(s: &str) -> HashSet<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3 && !STOP.contains(w))
        .map(|w| w.trim_end_matches('s').to_string())
        .collect()
}

/// Score members by overlap between the message and their name, label and job.
pub fn heuristic_pick(text: &str, members: &[Bot]) -> Vec<BotId> {
    let msg = words(text);
    let mut scored: Vec<(usize, BotId)> = members
        .iter()
        .map(|b| {
            let mut profile = words(&format!("{} {} {}", b.name, b.label, b.description));
            profile.extend(words(&b.slug.replace('-', " ")));
            (msg.intersection(&profile).count(), b.id)
        })
        .filter(|(s, _)| *s > 0)
        .collect();
    scored.sort_by_key(|s| std::cmp::Reverse(s.0));
    match scored.first() {
        None => vec![],
        Some((top, _)) => scored.iter().filter(|(s, _)| *s == *top).take(2).map(|(_, id)| *id).collect(),
    }
}

/// Prompt for the routing call.
pub fn routing_prompt(members: &[Bot], recent: &str, message: &str) -> String {
    let roster: Vec<String> = members
        .iter()
        .map(|b| format!("- {} ({}): {}", b.slug, if b.label.is_empty() { &b.name } else { &b.label }, b.summary()))
        .collect();
    format!(
        "You route messages in a group chat between a user and their AI teammates.\n\nTeammates:\n{}\n\nRecent conversation:\n{}\n\nNew message from the user:\n{}\n\n\
         Which teammates should answer? Pick only those whose job the message is about (usually one; none if it's chit-chat nobody needs to act on).\n\
         Reply with JSON only, like {{\"bots\": [\"slug\"]}}.",
        roster.join("\n"),
        if recent.trim().is_empty() { "(none)" } else { recent },
        message
    )
}

/// Read the routing answer; unknown slugs are ignored. `None` means it couldn't be read.
pub fn parse_routing(answer: &str, members: &[Bot]) -> Option<Vec<BotId>> {
    let start = answer.find('{')?;
    let end = answer.rfind('}')?;
    let v: serde_json::Value = serde_json::from_str(answer.get(start..=end)?).ok()?;
    let arr = v.get("bots")?.as_array()?;
    Some(
        arr.iter()
            .filter_map(|s| s.as_str())
            .filter_map(|s| members.iter().find(|b| b.slug == s.trim_start_matches('@')).map(|b| b.id))
            .collect(),
    )
}

/// Bots hand work off by mention when the MCP bridge isn't reachable from Hermes:
/// a line `HANDOFF @slug: task`.
pub fn parse_handoffs(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim().trim_start_matches(['-', '*', '>']).trim();
            let rest = l.strip_prefix("HANDOFF").or_else(|| l.strip_prefix("Handoff")).or_else(|| l.strip_prefix("handoff"))?;
            let rest = rest.trim_start().strip_prefix('@')?;
            let (slug, task) = rest.split_once(':')?;
            let slug = slug.trim().to_lowercase();
            let task = task.trim();
            (!slug.is_empty() && !task.is_empty()).then(|| (slug, task.to_string()))
        })
        .collect()
}

/// A bot answered `PASS` (nothing to add in a group).
pub fn is_pass(reply: &str) -> bool {
    let t = reply.trim().trim_matches(|c: char| c == '.' || c == '*' || c == '`' || c == '"').trim();
    t.eq_ignore_ascii_case("pass") || t.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{NewBot, Store};

    fn roster() -> (Store, Vec<Bot>) {
        let s = Store::in_memory().unwrap();
        for (n, l, d) in [
            ("Expenses", "Finance", "Receipts, reimbursements and the monthly budget."),
            ("Ops", "Operations", "Deploys, servers, on-call and incident follow-up."),
            ("Ops Lead", "Operations lead", "Coordinates the ops roster."),
            ("Scout", "Research", "Market research and competitor briefs."),
        ] {
            s.create_bot(NewBot { name: n.into(), label: l.into(), description: d.into(), ..Default::default() }).unwrap();
        }
        let b = s.bots().unwrap();
        (s, b)
    }

    #[test]
    fn mentions() {
        let (_s, b) = roster();
        let id = |n: &str| b.iter().find(|x| x.name == n).unwrap().id;
        assert_eq!(parse_mentions("@expenses can you file this?", &b).bots, vec![id("Expenses")]);
        assert_eq!(parse_mentions("hey @Ops Lead and @scout", &b).bots, vec![id("Ops Lead"), id("Scout")]);
        assert_eq!(parse_mentions("@ops-lead", &b).bots, vec![id("Ops Lead")]);
        assert_eq!(parse_mentions("@ops: deploy", &b).bots, vec![id("Ops")]);
        assert!(parse_mentions("mail me at x@opsbox.com", &b).bots.is_empty());
        assert!(parse_mentions("@everyone standup", &b).everyone);
        assert!(!parse_mentions("@everyonely", &b).everyone);
    }

    #[test]
    fn heuristic_routing() {
        let (_s, b) = roster();
        let picked = heuristic_pick("Can someone reimburse my receipts from the trip?", &b);
        assert_eq!(picked, vec![b.iter().find(|x| x.name == "Expenses").unwrap().id]);
        assert!(heuristic_pick("lol nice", &b).is_empty());
    }

    #[test]
    fn routing_answers() {
        let (_s, b) = roster();
        let p = routing_prompt(&b, "", "deploy please");
        assert!(p.contains("- ops (Operations): Deploys"));
        let ops = b.iter().find(|x| x.slug == "ops").unwrap().id;
        assert_eq!(parse_routing("Sure: {\"bots\": [\"ops\", \"nobody\"]}", &b), Some(vec![ops]));
        assert_eq!(parse_routing("{\"bots\": []}", &b), Some(vec![]));
        assert_eq!(parse_routing("no idea", &b), None);
    }

    #[test]
    fn handoff_lines_and_pass() {
        let h = parse_handoffs("Done.\nHANDOFF @expenses: file the $40 taxi receipt\n- handoff @ops: restart staging\nHANDOFF @x:");
        assert_eq!(
            h,
            vec![("expenses".to_string(), "file the $40 taxi receipt".to_string()), ("ops".to_string(), "restart staging".to_string())]
        );
        assert!(is_pass(" PASS. "));
        assert!(is_pass("`pass`"));
        assert!(!is_pass("Pass the salt"));
    }
}
