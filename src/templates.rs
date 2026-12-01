//! Suggested teammates and bot templates. A template carries a bot's identity, job and
//! routines, never its conversations, memory or logins (Grok Bot's "Share a copy" rule).

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::avatar::{Avatar, Shape};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RoutineTemplate {
    pub name: String,
    pub schedule: String,
    pub instruction: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BotTemplate {
    #[serde(default = "kind")]
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub avatar: Avatar,
    #[serde(default)]
    pub routines: Vec<RoutineTemplate>,
}

fn kind() -> String {
    "crew.bot-template.v1".into()
}

impl BotTemplate {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("template serialises")
    }
    pub fn from_json(s: &str) -> Result<Self> {
        let t: BotTemplate = serde_json::from_str(s)?;
        if t.kind != kind() {
            bail!("not a Crew bot template ({})", t.kind);
        }
        if t.name.trim().is_empty() {
            bail!("the template has no name");
        }
        Ok(t)
    }
}

fn t(name: &str, label: &str, shape: Shape, color: u32, description: &str, routines: &[(&str, &str, &str)]) -> BotTemplate {
    BotTemplate {
        kind: kind(),
        name: name.into(),
        label: label.into(),
        description: description.into(),
        avatar: Avatar { shape, color, face: true, image: None, pet: None, hermes_pet: false },
        routines: routines
            .iter()
            .map(|(n, s, i)| RoutineTemplate { name: (*n).into(), schedule: (*s).into(), instruction: (*i).into() })
            .collect(),
    }
}

pub fn suggested() -> Vec<BotTemplate> {
    vec![
        t(
            "Chief",
            "Chief of Staff",
            Shape::Star,
            0xffc857,
            "Be my main point of contact. Keep track of what I've asked for, route specialised work to the teammate who owns it, follow up on handoffs that stall, and tell me only what needs my judgment. Suggest a new focused bot when a kind of request keeps coming back.",
            &[],
        ),
        t(
            "Inbox",
            "Inbox & follow-ups",
            Shape::Cloud,
            0x56b4f0,
            "Triage what comes in: summarise threads, draft replies in my voice for me to approve, and keep a list of follow-ups with dates. Never send anything without my OK.",
            &[(
                "Morning triage",
                "weekdays at 8:30",
                "Summarise anything new since yesterday that needs me, with suggested replies as drafts.",
            )],
        ),
        t(
            "Ledger",
            "Expenses",
            Shape::Hexagon,
            0x4fd1a5,
            "Own expenses: collect receipts into /workspace/expenses, categorise them, keep a monthly CSV and flag anything unusual. Ask before submitting reimbursements.",
            &[("Monthly close", "0 9 1 * *", "Reconcile last month's receipts and post a short summary with totals by category.")],
        ),
        t(
            "Scout",
            "Research",
            Shape::Diamond,
            0xb48cff,
            "Research topics I give you and write briefs with sources: what's known, what's disputed, and what to do next. Separate facts from assumptions and link every claim.",
            &[],
        ),
        t(
            "Patch",
            "Engineering",
            Shape::Squircle,
            0x7c9cff,
            "Reproduce bugs, fix them in the repository under /workspace, run the tests and report what changed with the diff. Ask before pushing or touching production.",
            &[],
        ),
        t(
            "Beacon",
            "Ops & monitoring",
            Shape::Shield,
            0xff8a65,
            "Watch the services I care about, check health endpoints and logs, and tell me when something looks wrong with the evidence. Never restart or change production without asking.",
            &[(
                "Health check",
                "every 2 hours",
                "Check the health of the services listed in /workspace/ops/services.txt and report only problems.",
            )],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_round_trip_and_schedules_parse() {
        for t in suggested() {
            let back = BotTemplate::from_json(&t.to_json()).unwrap();
            assert_eq!(back, t);
            for r in &t.routines {
                crate::schedule::Schedule::parse(&r.schedule).unwrap_or_else(|e| panic!("{}: {e}", r.schedule));
            }
        }
        assert!(BotTemplate::from_json("{\"kind\":\"x\",\"name\":\"a\"}").is_err());
        assert!(BotTemplate::from_json("{\"kind\":\"crew.bot-template.v1\",\"name\":\" \"}").is_err());
        let minimal = BotTemplate::from_json("{\"kind\":\"crew.bot-template.v1\",\"name\":\"Solo\"}").unwrap();
        assert!(minimal.routines.is_empty());
    }
}
