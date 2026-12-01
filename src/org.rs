//! The team's hierarchy: a Chief of Staff at the top, Leads who run a team, and Specialists who
//! do hands-on work, each reporting to one manager.
//!
//! With the chain of command on (the default), handoffs follow the org chart: a bot can message
//! its manager, its direct reports and its peers (same manager); Leads and the Chief can reach
//! anyone below them. Anything else goes up with `escalate`. The Chief can reach everyone.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::store::{Bot, BotId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Chief,
    Lead,
    #[default]
    Specialist,
}

pub const ROLES: [Role; 3] = [Role::Chief, Role::Lead, Role::Specialist];

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Chief => "chief",
            Role::Lead => "lead",
            Role::Specialist => "specialist",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "chief" | "chief of staff" | "chief_of_staff" => Role::Chief,
            "lead" | "manager" | "team lead" => Role::Lead,
            _ => Role::Specialist,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Role::Chief => "Chief of Staff",
            Role::Lead => "Lead",
            Role::Specialist => "Specialist",
        }
    }
    /// What the role means, for the bot's SOUL.md and instructions.
    pub fn duties(self) -> &'static str {
        match self {
            Role::Chief => {
                "You are the Chief of Staff: the user's main point of contact and the top of the team. Keep track of what the user wants, route each piece of work to the Lead or Specialist who owns that area, follow up on work that stalls, and bring the user only decisions, blockers and finished results, summarised. Suggest a new bot (or a new Lead for a growing area) when a kind of work keeps coming back."
            }
            Role::Lead => {
                "You are a Lead: you run a small team. Break incoming work into clear tasks for your direct reports (one owner and a finish line each), check what they hand back, combine it, and report the result up to your manager. Do hands-on work yourself only when it's quicker than delegating. Escalate decisions above your area."
            }
            Role::Specialist => {
                "You are a Specialist: you do the hands-on work in your area and own it end to end. Report results to whoever assigned the work. When you're blocked, or a request is outside your area, escalate to your manager instead of going around them."
            }
        }
    }
}

pub struct Org<'a> {
    pub bots: &'a [Bot],
    by_id: HashMap<BotId, &'a Bot>,
}

impl<'a> Org<'a> {
    pub fn new(bots: &'a [Bot]) -> Self {
        Self { bots, by_id: bots.iter().map(|b| (b.id, b)).collect() }
    }

    pub fn get(&self, id: BotId) -> Option<&'a Bot> {
        self.by_id.get(&id).copied()
    }

    pub fn chief(&self) -> Option<&'a Bot> {
        self.bots.iter().find(|b| b.role == Role::Chief || b.primary)
    }

    /// A bot's manager (dangling links are ignored).
    pub fn manager(&self, id: BotId) -> Option<&'a Bot> {
        self.get(id)?.reports_to.filter(|m| *m != id).and_then(|m| self.get(m))
    }

    pub fn reports(&self, id: BotId) -> Vec<&'a Bot> {
        self.bots.iter().filter(|b| b.reports_to == Some(id) && b.id != id).collect()
    }

    pub fn peers(&self, id: BotId) -> Vec<&'a Bot> {
        // Bots with the same manager; top-level bots (no manager) are peers of each other.
        let Some(me) = self.get(id) else { return vec![] };
        self.bots.iter().filter(|b| b.reports_to == me.reports_to && b.id != id).collect()
    }

    /// Everyone below `id`.
    pub fn descendants(&self, id: BotId) -> HashSet<BotId> {
        let mut out = HashSet::new();
        let mut stack = vec![id];
        while let Some(x) = stack.pop() {
            for r in self.reports(x) {
                if out.insert(r.id) {
                    stack.push(r.id);
                }
            }
        }
        out.remove(&id);
        out
    }

    /// Managers above `id`, nearest first.
    pub fn chain_up(&self, id: BotId) -> Vec<&'a Bot> {
        let mut v = vec![];
        let mut seen = HashSet::from([id]);
        let mut cur = id;
        while let Some(m) = self.manager(cur) {
            if !seen.insert(m.id) {
                break;
            }
            v.push(m);
            cur = m.id;
        }
        v
    }

    /// Can `bot` report to `manager`? (No self, no loops.)
    pub fn check_manager(&self, bot: BotId, manager: Option<BotId>) -> Result<(), String> {
        let Some(m) = manager else { return Ok(()) };
        if m == bot {
            return Err("a bot can't report to itself".into());
        }
        if self.get(m).is_none() {
            return Err("that manager doesn't exist".into());
        }
        if self.descendants(bot).contains(&m) {
            let name = self.get(m).map(|b| b.name.as_str()).unwrap_or("?");
            return Err(format!("{name} already reports to it; that would make a loop"));
        }
        Ok(())
    }

    /// May `from` hand work to `to`? `chain`: follow the org chart.
    pub fn allowed(&self, from: BotId, to: BotId, chain: bool) -> bool {
        if from == to {
            return false;
        }
        let (Some(f), Some(t)) = (self.get(from), self.get(to)) else { return false };
        if !chain || f.role == Role::Chief {
            return true;
        }
        f.reports_to == Some(to)
            || t.reports_to == Some(from)
            || f.reports_to == t.reports_to
            || (f.role == Role::Lead && self.descendants(from).contains(&to))
    }

    /// Like [`Self::allowed`], with an explanation the bot can act on.
    pub fn can_contact(&self, from: BotId, to: BotId, chain: bool) -> Result<(), String> {
        if from == to {
            return Err("that's you".into());
        }
        let Some(t) = self.get(to) else { return Err("unknown bot".into()) };
        if self.allowed(from, to, chain) {
            return Ok(());
        }
        let via = self.manager(from).map(|m| format!("{} (@{})", m.name, m.slug)).unwrap_or_else(|| "the Chief of Staff".into());
        let reach: Vec<String> = self.contacts(from, chain).iter().map(|b| format!("@{}", b.slug)).collect();
        Err(format!(
            "{} isn't in your chain of command. Ask your manager {via} to route it (use escalate), or message someone you can reach: {}",
            t.name,
            reach.join(", ")
        ))
    }

    /// Everyone `from` may message.
    pub fn contacts(&self, from: BotId, chain: bool) -> Vec<&'a Bot> {
        self.bots.iter().filter(|b| self.allowed(from, b.id, chain)).collect()
    }

    /// Depth-first order for trees: the Chief, then each manager followed by their reports.
    /// Bots whose manager is missing are roots after the Chief.
    pub fn tree(&self) -> Vec<(usize, &'a Bot)> {
        let mut out = vec![];
        let mut seen = HashSet::new();
        let mut roots: Vec<&Bot> = self.bots.iter().filter(|b| self.manager(b.id).is_none()).collect();
        roots.sort_by_key(|b| (b.role != Role::Chief, !b.primary, b.sort));
        fn walk<'a>(org: &Org<'a>, b: &'a Bot, depth: usize, out: &mut Vec<(usize, &'a Bot)>, seen: &mut HashSet<BotId>) {
            if !seen.insert(b.id) {
                return;
            }
            out.push((depth, b));
            let mut kids = org.reports(b.id);
            kids.sort_by_key(|k| (k.role != Role::Lead, !k.pinned, k.sort));
            for k in kids {
                walk(org, k, depth + 1, out, seen);
            }
        }
        for r in roots {
            walk(self, r, 0, &mut out, &mut seen);
        }
        // Anything left is in a loop (shouldn't happen): show it at the top level.
        for b in self.bots {
            if !seen.contains(&b.id) {
                walk(self, b, 0, &mut out, &mut seen);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{NewBot, Store};

    /// chief → {ops (lead) → {deploy, oncall}, ledger}
    fn team() -> (Store, Vec<Bot>) {
        let s = Store::in_memory().unwrap();
        let chief = s.create_bot(NewBot { name: "Chief".into(), primary: true, ..Default::default() }).unwrap();
        let ops = s.create_bot(NewBot { name: "Ops".into(), role: Some(Role::Lead), ..Default::default() }).unwrap();
        s.create_bot(NewBot { name: "Deploy".into(), reports_to: Some(ops.id), ..Default::default() }).unwrap();
        s.create_bot(NewBot { name: "Oncall".into(), reports_to: Some(ops.id), ..Default::default() }).unwrap();
        s.create_bot(NewBot { name: "Ledger".into(), ..Default::default() }).unwrap();
        let _ = chief;
        let b = s.bots().unwrap();
        (s, b)
    }

    fn id(b: &[Bot], n: &str) -> BotId {
        b.iter().find(|x| x.name == n).unwrap().id
    }

    #[test]
    fn structure() {
        let (_s, b) = team();
        let o = Org::new(&b);
        assert_eq!(o.chief().unwrap().name, "Chief");
        assert_eq!(o.manager(id(&b, "Deploy")).unwrap().name, "Ops");
        assert_eq!(o.manager(id(&b, "Ledger")).unwrap().name, "Chief", "new bots report to the chief");
        assert_eq!(o.reports(id(&b, "Ops")).len(), 2);
        assert_eq!(o.peers(id(&b, "Deploy")).iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["Oncall"]);
        assert_eq!(o.descendants(id(&b, "Chief")).len(), 4);
        assert_eq!(o.chain_up(id(&b, "Deploy")).iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["Ops", "Chief"]);
        let tree: Vec<(usize, &str)> = o.tree().iter().map(|(d, x)| (*d, x.name.as_str())).collect();
        assert_eq!(tree, vec![(0, "Chief"), (1, "Ops"), (2, "Deploy"), (2, "Oncall"), (1, "Ledger")]);
    }

    #[test]
    fn no_loops() {
        let (_s, b) = team();
        let o = Org::new(&b);
        assert!(o.check_manager(id(&b, "Ops"), Some(id(&b, "Deploy"))).unwrap_err().contains("loop"));
        assert!(o.check_manager(id(&b, "Ops"), Some(id(&b, "Ops"))).is_err());
        assert!(o.check_manager(id(&b, "Deploy"), Some(id(&b, "Ledger"))).is_ok());
        assert!(o.check_manager(id(&b, "Deploy"), None).is_ok());
    }

    #[test]
    fn chain_of_command() {
        let (_s, b) = team();
        let o = Org::new(&b);
        let ok = |f: &str, t: &str| o.can_contact(id(&b, f), id(&b, t), true).is_ok();
        assert!(ok("Chief", "Deploy"), "the chief reaches everyone");
        assert!(ok("Ops", "Deploy") && ok("Deploy", "Ops"), "manager ↔ report");
        assert!(ok("Deploy", "Oncall"), "peers");
        assert!(ok("Ops", "Ledger"), "peers under the chief");
        assert!(ok("Ops", "Chief") && ok("Ledger", "Chief"), "up to your manager");
        assert!(!ok("Deploy", "Ledger"), "not across teams");
        assert!(!ok("Deploy", "Chief"), "not skipping a level");
        let err = o.can_contact(id(&b, "Deploy"), id(&b, "Ledger"), true).unwrap_err();
        assert!(err.contains("Ops (@ops)") && err.contains("escalate"), "{err}");
        assert!(o.can_contact(id(&b, "Deploy"), id(&b, "Ledger"), false).is_ok(), "open policy");
        assert!(o.can_contact(id(&b, "Deploy"), id(&b, "Deploy"), false).is_err());
        assert_eq!(o.contacts(id(&b, "Deploy"), true).len(), 2);
        assert_eq!(Role::parse("Chief of Staff"), Role::Chief);
        assert_eq!(Role::parse("manager"), Role::Lead);
        assert_eq!(Role::parse("anything"), Role::Specialist);
    }
}
