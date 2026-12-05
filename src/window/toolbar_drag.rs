use crate::state::ToolbarEdge;
use gtk4::{gdk, graphene, prelude::*, DrawingArea, EventSequenceState, GestureDrag, Overlay, PropagationPhase};
use std::{cell::Cell, rc::Rc};

fn drop_edge(x: f64, y: f64, width: i32, height: i32) -> Option<ToolbarEdge> {
    let (width, height) = (f64::from(width), f64::from(height));
    if !(0.0..=width).contains(&x) || !(0.0..=height).contains(&y) {
        return None;
    }
    ToolbarEdge::ALL
        .into_iter()
        .zip([y, height - y, x, width - x])
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .filter(|(_, distance)| *distance <= 48.0)
        .map(|(edge, _)| edge)
}

pub(crate) struct ToolbarDrag {
    guides: DrawingArea,
    target: Rc<Cell<Option<ToolbarEdge>>>,
}

impl ToolbarDrag {
    pub fn install(root: &Overlay) -> Self {
        let guides = DrawingArea::new();
        guides.set_can_target(false);
        guides.set_visible(false);
        root.add_overlay(&guides);
        root.set_measure_overlay(&guides, false);
        let target = Rc::new(Cell::new(None));
        guides.set_draw_func({
            let target = Rc::clone(&target);
            move |_, cr, width, height| {
                let (w, h) = (f64::from(width), f64::from(height));
                for (edge, (x1, y1, x2, y2)) in ToolbarEdge::ALL.into_iter().zip([
                    (5.0, 5.0, w - 5.0, 5.0),
                    (5.0, h - 5.0, w - 5.0, h - 5.0),
                    (5.0, 5.0, 5.0, h - 5.0),
                    (w - 5.0, 5.0, w - 5.0, h - 5.0),
                ]) {
                    let active = target.get() == Some(edge);
                    cr.set_dash(if active { &[] } else { &[8.0, 5.0] }, 0.0);
                    cr.set_line_width(if active { 6.0 } else { 4.0 });
                    cr.set_source_rgba(0.0, 0.0, 0.0, 0.85);
                    cr.move_to(x1, y1);
                    cr.line_to(x2, y2);
                    let _ = cr.stroke_preserve();
                    cr.set_line_width(if active { 4.0 } else { 2.0 });
                    cr.set_source_rgba(0.43, 0.77, 1.0, 1.0);
                    let _ = cr.stroke();
                }
            }
        });
        Self { guides, target }
    }

    pub fn attach(&self, bar: &gtk4::Box, root: &Overlay, on_drop: Rc<dyn Fn(ToolbarEdge)>) {
        let drag = GestureDrag::new();
        drag.set_button(gdk::BUTTON_PRIMARY);
        drag.set_propagation_phase(PropagationPhase::Capture);
        let guides = self.guides.downgrade();
        let target = Rc::clone(&self.target);
        let start = Rc::new(Cell::new(None));
        let active = Rc::new(Cell::new(false));

        drag.connect_drag_begin({
            let bar = bar.downgrade();
            let root = root.downgrade();
            let start = Rc::clone(&start);
            move |drag, x, y| {
                let point = bar.upgrade().zip(root.upgrade()).and_then(|(bar, root)| {
                    let picked = bar.pick(x, y, gtk4::PickFlags::DEFAULT)?;
                    if picked != bar.clone().upcast::<gtk4::Widget>()
                        && !picked.has_css_class("toolbar-drag-space")
                        && !picked.is::<gtk4::Viewport>()
                    {
                        return None;
                    }
                    bar.compute_point(&root, &graphene::Point::new(x as f32, y as f32))
                });
                start.set(point);
                if point.is_none() {
                    drag.set_state(EventSequenceState::Denied);
                }
            }
        });

        let edge_at = Rc::new({
            let root = root.downgrade();
            move |dx, dy| {
                let root = root.upgrade()?;
                let point = start.get()?;
                drop_edge(f64::from(point.x()) + dx, f64::from(point.y()) + dy, root.width(), root.height())
            }
        });
        drag.connect_drag_update({
            let (guides, target, active, edge_at) =
                (guides.clone(), Rc::clone(&target), Rc::clone(&active), Rc::clone(&edge_at));
            move |drag, dx, dy| {
                if !active.get() {
                    if dx.hypot(dy) < crate::toolbar_reorder::THRESHOLD || !drag.set_state(EventSequenceState::Claimed) {
                        return;
                    }
                    active.set(true);
                }
                if let Some(guides) = guides.upgrade() {
                    target.set(edge_at(dx, dy));
                    guides.set_visible(true);
                    guides.queue_draw();
                }
            }
        });
        let finish = Rc::new(move || {
            let was_active = active.replace(false);
            if let Some(guides) = guides.upgrade() {
                guides.set_visible(false);
            }
            was_active
        });
        drag.connect_drag_end({
            let finish = Rc::clone(&finish);
            move |drag, dx, dy| {
                let released = drag.current_event().is_some_and(|event| {
                    matches!(event.event_type(), gdk::EventType::ButtonRelease | gdk::EventType::TouchEnd)
                });
                if finish() && released {
                    if let Some(edge) = edge_at(dx, dy) {
                        on_drop(edge);
                    }
                }
            }
        });
        drag.connect_cancel(move |_, _| { finish(); });
        bar.add_controller(drag);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_drop_targets_use_logical_edges() {
        for (width, height) in [(640, 720), (1920, 1080)] {
            let (w, h) = (f64::from(width), f64::from(height));
            for (x, y, edge) in [
                (w / 2.0, 13.0, ToolbarEdge::Top),
                (w / 2.0, h - 13.0, ToolbarEdge::Bottom),
                (13.0, h / 2.0, ToolbarEdge::Left),
                (w - 13.0, h / 2.0, ToolbarEdge::Right),
                (4.0, h - 10.0, ToolbarEdge::Left),
            ] {
                assert_eq!(drop_edge(x, y, width, height), Some(edge));
            }
            assert_eq!(drop_edge(w / 2.0, h / 2.0, width, height), None);
            assert_eq!(drop_edge(-1.0, 0.0, width, height), None);
        }
    }
}
