use gtk4::{glib, graphene, gsk, prelude::*, subclass::prelude::*, Orientation};
use std::cell::OnceCell;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VerticalLabel(pub OnceCell<gtk4::Label>);

    #[glib::object_subclass]
    impl ObjectSubclass for VerticalLabel {
        const NAME: &'static str = "SdVerticalLabel";
        type Type = super::VerticalLabel;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for VerticalLabel {
        fn dispose(&self) {
            if let Some(label) = self.0.get().filter(|label| label.parent().is_some()) {
                label.unparent();
            }
        }
    }

    impl WidgetImpl for VerticalLabel {
        fn measure(&self, orientation: Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let axis = if orientation == Orientation::Vertical {
                Orientation::Horizontal
            } else {
                Orientation::Vertical
            };
            let (min, natural, _, _) = self.0.get().unwrap().measure(axis, for_size);
            // Reserve the name's length (already capped by max-width-chars).
            // The sidebar scrolls; a narrow viewport must not reduce it to an ellipsis.
            let min = if axis == Orientation::Horizontal { natural } else { min };
            (min, natural, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let transform = gsk::Transform::new()
                .translate(&graphene::Point::new(width as f32, 0.0))
                .rotate(90.0);
            self.0.get().unwrap().allocate(height, width, -1, Some(transform));
        }

        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            self.obj().snapshot_child(self.0.get().unwrap(), snapshot);
        }
    }
}

glib::wrapper! {
    pub struct VerticalLabel(ObjectSubclass<imp::VerticalLabel>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl VerticalLabel {
    pub(super) fn new(label: &gtk4::Label) -> Self {
        let widget: Self = glib::Object::new();
        widget.imp().0.set(label.clone()).unwrap();
        label.set_parent(&widget);
        widget
    }
}
