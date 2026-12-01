//! The org chart: the Chief of Staff on top, each manager above their reports, every bot
//! animated with what it's doing. Click a bot to open its chat; drag it onto another bot to
//! change who it reports to; right-click for its role.

use std::collections::HashMap;

use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};

use super::{CrewApp, avatar, theme};
use crate::org::{Org, Role};
use crate::store::{Bot, BotId};

const NODE_W: f32 = 168.0;
const NODE_H: f32 = 132.0;
const GAP_X: f32 = 18.0;
const GAP_Y: f32 = 56.0;

/// Tidy top-down layout: each subtree is as wide as its leaves; parents centre over children.
pub fn layout(bots: &[Bot]) -> HashMap<BotId, Pos2> {
    let org = Org::new(bots);
    let mut roots: Vec<&Bot> = bots.iter().filter(|b| org.manager(b.id).is_none()).collect();
    roots.sort_by_key(|b| (b.role != Role::Chief, !b.primary, b.sort));
    fn width(org: &Org, id: BotId) -> f32 {
        let kids = org.reports(id);
        if kids.is_empty() { NODE_W + GAP_X } else { kids.iter().map(|k| width(org, k.id)).sum::<f32>().max(NODE_W + GAP_X) }
    }
    fn place(org: &Org, id: BotId, left: f32, depth: usize, out: &mut HashMap<BotId, Pos2>) {
        let w = width(org, id);
        out.insert(id, pos2(left + w / 2.0, depth as f32 * (NODE_H + GAP_Y) + NODE_H / 2.0));
        let mut x = left;
        let mut kids = org.reports(id);
        kids.sort_by_key(|k| (k.role != Role::Lead, k.sort));
        for k in kids {
            if out.contains_key(&k.id) {
                continue;
            }
            place(org, k.id, x, depth + 1, out);
            x += width(org, k.id);
        }
    }
    let mut out = HashMap::new();
    let mut x = 0.0;
    for r in roots {
        place(&org, r.id, x, 0, &mut out);
        x += width(&org, r.id);
    }
    out
}

enum OrgAction {
    Open(BotId),
    Move(BotId, BotId),
    Role(BotId, Role),
    Chief(BotId),
}

impl CrewApp {
    pub(super) fn org_view(&mut self, ui: &mut Ui) {
        let p = theme::palette(self.dark());
        let cfg = self.config();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Org chart").size(22.0).strong());
            ui.add_space(10.0);
            let mut chain = cfg.behaviour.chain_of_command;
            if ui
                .checkbox(&mut chain, "Chain of command")
                .on_hover_text("Bots message their manager, their reports and teammates; anything else goes up the chain")
                .changed()
            {
                let _ = self.engine.update_config(|c| c.behaviour.chain_of_command = chain);
                let _ = self.engine.write_all_profiles();
            }
        });
        ui.label(
            RichText::new("Click a bot to open its chat. Drag a bot onto another to change who it reports to. Right-click for its role.")
                .small()
                .color(p.muted),
        );
        ui.add_space(8.0);
        let bots: Vec<Bot> = self.bots.iter().filter(|b| !b.hidden).cloned().collect();
        if bots.is_empty() {
            ui.label(RichText::new("No bots yet.").color(p.muted));
            return;
        }
        let pos = layout(&bots);
        // The bot being carried dangles.
        self.images.held = self.org_drag.and_then(|d| bots.iter().find(|b| b.id == d)).map(|b| avatar::seed_of(&b.avatar));
        let max = pos.values().fold(vec2(0.0, 0.0), |m, q| vec2(m.x.max(q.x + NODE_W / 2.0), m.y.max(q.y + NODE_H / 2.0)));
        let dir = self.paths.avatars();
        let mut action = None;
        egui::ScrollArea::both().id_salt("org").auto_shrink(false).show(ui, |ui| {
            let avail = ui.available_width();
            let (area, _) = ui.allocate_exact_size(vec2(max.x.max(avail), max.y + 20.0), Sense::hover());
            let off = area.min.to_vec2() + vec2(((avail - max.x) / 2.0).max(0.0), 4.0);
            let at = |id: BotId| pos.get(&id).map(|q| *q + off);
            // Edges: elbow connectors from manager to report.
            let painter = ui.painter_at(area);
            for b in &bots {
                if let (Some(m), Some(c)) = (b.reports_to.and_then(at), at(b.id)) {
                    let y_mid = m.y + NODE_H / 2.0 + GAP_Y / 2.0;
                    let st = Stroke::new(1.5, p.border);
                    painter.line_segment([pos2(m.x, m.y + NODE_H / 2.0), pos2(m.x, y_mid)], st);
                    painter.line_segment([pos2(m.x, y_mid), pos2(c.x, y_mid)], st);
                    painter.line_segment([pos2(c.x, y_mid), pos2(c.x, c.y - NODE_H / 2.0)], st);
                }
            }
            let pointer = ui.input(|i| i.pointer.interact_pos());
            let released = ui.input(|i| i.pointer.any_released());
            let mut hovered_node = None;
            for b in &bots {
                let Some(c) = at(b.id) else { continue };
                let rect = Rect::from_center_size(c, vec2(NODE_W, NODE_H));
                let resp = ui.interact(rect, egui::Id::unique(("org-node", b.id)), Sense::click_and_drag());
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Org: {}", b.name)));
                if pointer.is_some_and(|q| rect.contains(q)) {
                    hovered_node = Some(b.id);
                }
                let dragging_me = self.org_drag == Some(b.id);
                let drop_target = self.org_drag.is_some_and(|d| d != b.id) && resp.contains_pointer();
                let selected = self.current_bot().is_some_and(|x| x.id == b.id);
                let fill = if drop_target {
                    p.accent.gamma_multiply(0.25)
                } else if selected {
                    p.raised
                } else {
                    p.surface
                };
                let border = if drop_target || selected { p.accent } else { p.border };
                painter.rect(rect.shrink(2.0), 14.0, fill, Stroke::new(1.0, border), egui::StrokeKind::Inside);
                let state = self.pet_state(b.id);
                let av = Rect::from_center_size(pos2(c.x, rect.top() + 38.0), vec2(60.0, 60.0));
                if !dragging_me {
                    avatar::paint_state(ui, av, &b.avatar, state, &mut self.images, &dir);
                }
                let name = if b.primary { format!("★ {}", b.name) } else { b.name.clone() };
                painter.text(pos2(c.x, rect.top() + 80.0), Align2::CENTER_CENTER, &name, FontId::proportional(14.5), p.text);
                let role_color = match b.role {
                    Role::Chief => p.accent,
                    Role::Lead => p.ok,
                    Role::Specialist => p.muted,
                };
                let sub = if b.label.is_empty() || b.label.eq_ignore_ascii_case(b.role.label()) {
                    b.role.label().to_string()
                } else {
                    format!("{} · {}", b.role.label(), b.label)
                };
                painter.text(pos2(c.x, rect.top() + 98.0), Align2::CENTER_CENTER, clip(&sub, 26), FontId::proportional(12.0), role_color);
                let status = self.status.get(&b.id).cloned().unwrap_or_default();
                let status = if status == b.label { state.label().to_string() } else { status };
                painter.text(pos2(c.x, rect.top() + 115.0), Align2::CENTER_CENTER, clip(&status, 28), FontId::proportional(11.5), p.muted);
                let resp = resp.on_hover_text(b.summary());
                if resp.drag_started() && !b.primary {
                    self.org_drag = Some(b.id);
                }
                if resp.clicked() {
                    action = Some(OrgAction::Open(b.id));
                }
                resp.context_menu(|ui| {
                    if ui.button("Open chat").clicked() {
                        action = Some(OrgAction::Open(b.id));
                        ui.close();
                    }
                    if !b.primary {
                        if ui.button("Make Chief of Staff").clicked() {
                            action = Some(OrgAction::Chief(b.id));
                            ui.close();
                        }
                        for r in [Role::Lead, Role::Specialist] {
                            if ui.radio(b.role == r, r.label()).on_hover_text(r.duties()).clicked() {
                                action = Some(OrgAction::Role(b.id, r));
                                ui.close();
                            }
                        }
                    }
                });
            }
            // The dragged bot follows the pointer.
            if let (Some(d), Some(q)) = (self.org_drag, pointer)
                && let Some(b) = bots.iter().find(|b| b.id == d)
            {
                let r = Rect::from_center_size(q, vec2(60.0, 60.0));
                let lp = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("org-drag")));
                lp.circle_filled(r.center(), 34.0, Color32::from_black_alpha(40));
                let child = ui.new_child(
                    egui::UiBuilder::new().layer_id(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("org-drag"))).max_rect(r),
                );
                let st = self.pet_state(b.id);
                avatar::paint_state(&child, r, &b.avatar, st, &mut self.images, &dir);
            }
            if released
                && let Some(d) = self.org_drag.take()
                && let Some(t) = hovered_node
                && t != d
            {
                action = Some(OrgAction::Move(d, t));
            }
        });
        if let Some(a) = action {
            self.org_action(a);
        }
    }

    fn org_action(&mut self, a: OrgAction) {
        let res: anyhow::Result<()> = (|| {
            match a {
                OrgAction::Open(id) => self.open_bot(id),
                OrgAction::Move(id, to) => {
                    let mut b = self.engine.store().bot(id)?;
                    b.reports_to = Some(to);
                    self.engine.update_bot(&b)?;
                    let m = self.engine.store().bot(to)?;
                    self.toast(format!("{} now reports to {}.", b.name, m.name));
                }
                OrgAction::Role(id, r) => {
                    let mut b = self.engine.store().bot(id)?;
                    b.role = r;
                    self.engine.update_bot(&b)?;
                }
                OrgAction::Chief(id) => self.engine.set_primary(id)?,
            }
            Ok(())
        })();
        if let Err(e) = res {
            self.toast(format!("{e:#}"));
        }
    }
}

fn clip(s: &str, n: usize) -> String {
    let one = crate::engine::one_line(s);
    if one.chars().count() > n { format!("{}…", one.chars().take(n - 1).collect::<String>()) } else { one }
}
