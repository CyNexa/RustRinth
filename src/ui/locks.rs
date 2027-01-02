//! One policy for disabled controls, queued actions and final confirmations.
use super::{AsyncEvent, Removal, RustRinthApp, UiAction};

#[derive(Clone, Copy, Default, Debug)]
pub struct Locks {
    pub busy: bool,
    pub playing: bool,
    pub detail_running: bool,
    pub target_running: bool,
}

impl RustRinthApp {
    pub fn locks(&self) -> Locks {
        let active = |id: &str| {
            self.instances.running_pids.contains_key(id)
                || self.instances.launching_ids.contains(id)
        };
        Locks {
            busy: self.download_job.active
                || self.writing
                || self.instances.is_creating
                || self.accounts.detecting_java
                || self.settings.clearing_cache
                || self.settings.saving.is_some()
                || !self.instances.launching_ids.is_empty(),
            playing: !self.instances.running_pids.is_empty()
                || !self.instances.launching_ids.is_empty(),
            detail_running: active(&self.instance_detail.instance_id),
            target_running: self
                .search
                .target_instance_id
                .as_deref()
                .is_some_and(active),
        }
    }
}

impl Locks {
    pub fn reason(self, protected: bool) -> Option<&'static str> {
        if protected {
            Some("Stop Minecraft before making this change.")
        } else if self.busy {
            Some("Wait for the current operation to finish.")
        } else {
            None
        }
    }

    pub fn install(self, modpack: bool) -> Option<&'static str> {
        self.reason(!modpack && self.target_running)
    }

    pub fn blocked(self, action: &UiAction) -> Option<&'static str> {
        use UiAction::*;
        match action {
            ConfirmRemoval(Removal::Project(_))
            | RemoveInstalledProject(_)
            | ToggleProjectEnabled { .. }
            | UpdateAllInstalledProjects
            | SaveInstanceName
            | PickInstanceIcon
            | ClearInstanceIcon
            | SaveInstanceVersion
            | SaveInstanceOverrides
            | PickOverrideJavaFile => self.reason(self.detail_running),
            ConfirmDeleteModal(_)
            | DeleteInstance(_)
            | RepairInstance
            | ClearAppCache
            | ConfirmRemoval(_)
            | CreateOfflineAccount
            | SetActiveAccount(_)
            | RemoveAccount(_)
            | DetectJava
            | PickCustomJavaFile
            | PickCustomJavaFolder
            | AddCustomJavaPath
            | RemoveJavaVersion(_)
            | InstallZuluJava(_) => self.reason(self.playing),
            QuickInstallProject { project_type, .. }
            | InstallProjectVersion { project_type, .. } => {
                self.install(project_type.eq_ignore_ascii_case("modpack"))
            }
            LaunchInstance(_) | CreateInstance | SaveLaunchDefaults | CloseOnLaunchToggled(_) => {
                self.reason(false)
            }
            _ => None,
        }
    }
}

// Only one of these writes may be dispatched at a time. A successful file
// selection continues into the save/probe task; cancellation ends it here.
pub fn write_finished(event: &AsyncEvent) -> bool {
    use AsyncEvent::*;
    matches!(
        event,
        InstanceDeleted(_)
            | ProjectEnabledUpdated { .. }
            | ProjectRemoved { .. }
            | InstanceNameSaved(_)
            | InstanceIconPicked { path: None, .. }
            | InstanceIconSaved { .. }
            | InstanceRepaired(_)
            | InstanceVersionSaved(_)
            | InstanceOverridesSaved(_)
            | OfflineAccountCreated(_)
            | AccountActionCompleted(_)
            | CustomJavaFilePicked(None)
            | CustomJavaFolderPicked(None)
            | CustomJavaAdded(_)
            | JavaRemoved(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use UiAction::*;
    #[test]
    fn playing_protects_shared_resources_and_active_instance() {
        let locks = Locks {
            playing: true,
            detail_running: true,
            target_running: true,
            busy: false,
        };
        for action in [
            ConfirmDeleteModal("idle".into()),
            DeleteInstance("game".into()),
            ConfirmRemoval(Removal::Account("user".into())),
            RemoveAccount("user".into()),
            RemoveJavaVersion(21),
            InstallZuluJava(21),
            SetActiveAccount("user".into()),
            RepairInstance,
            ClearAppCache,
            SaveInstanceVersion,
            SaveInstanceOverrides,
            ToggleProjectEnabled {
                project_row_id: 1,
                enabled: false,
            },
            RemoveInstalledProject(1),
            UpdateAllInstalledProjects,
        ] {
            assert!(locks.blocked(&action).is_some(), "{action:?}");
            assert!(Locks::default().blocked(&action).is_none());
        }
        assert!(locks.install(false).is_some());
        assert!(locks.install(true).is_none());
        assert!(
            locks
                .blocked(&StopInstance {
                    instance_id: "game".into(),
                    pid: 7
                })
                .is_none()
        );
        let idle = Locks {
            detail_running: false,
            target_running: false,
            ..locks
        };
        assert!(idle.install(false).is_none());
        assert!(idle.blocked(&SaveInstanceVersion).is_none());
    }

    #[test]
    fn busy_blocks_conflicting_actions_but_allows_navigation() {
        let locks = Locks {
            busy: true,
            ..Default::default()
        };
        assert!(locks.blocked(&LaunchInstance("a".into())).is_some());
        assert!(locks.blocked(&DeleteInstance("a".into())).is_some());
        assert!(locks.install(true).is_some());
        assert!(locks.blocked(&NavigateBack).is_none());
        assert!(write_finished(&AsyncEvent::CustomJavaFilePicked(None)));
        assert!(!write_finished(&AsyncEvent::CustomJavaFilePicked(Some(
            "java".into()
        ))));
        assert!(write_finished(&AsyncEvent::CustomJavaAdded(Err(
            "invalid".into()
        ))));
    }
}
