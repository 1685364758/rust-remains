//! Menus in a shared room have independent roots. The camera owns each
//! root's lifetime, and all rows and controls inherit its target.
use super::*;
use crate::client::ViewOf;

impl Menu {
    pub(super) fn bind_root(&self, commands: &mut Commands, root: Entity) {
        if let Some(camera) = self.camera {
            commands
                .entity(root)
                .insert((UiTargetCamera(camera), ViewOf(camera)));
        }
    }
}

#[derive(SystemParam)]
pub(super) struct Surface<'w, 's> {
    parents: Query<'w, 's, &'static ChildOf>,
    targets: Query<'w, 's, &'static UiTargetCamera>,
}

impl Surface<'_, '_> {
    pub(super) fn owns(&self, menu: &Menu, entity: Entity) -> bool {
        menu.camera.is_none_or(|camera| {
            let root = self.parents.root_ancestor::<ChildOf>(entity);
            self.targets
                .get(root)
                .is_ok_and(|target| target.0 == camera)
        })
    }
}
