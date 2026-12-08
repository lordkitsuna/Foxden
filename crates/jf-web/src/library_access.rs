//! `LibraryAccess`: the "Library Access" fieldset of the add-user and
//! access pages (jellyfin-web's `AccessContainer`): access to every
//! library, or to the ticked ones (`EnableAllFolders`,
//! `EnabledFolders`). The libraries are the server's virtual folders,
//! whose item ids are the ids a policy names.

use jf_model::JfGuid;
use jf_model::generated::objects::UserPolicy;
use jf_model::generated::objects::VirtualFolderInfo;
use leptos::prelude::*;

use crate::posted_form::PostedForm;
use crate::translations::Translations;

/// The fieldset, ticked as `policy` says.
#[component]
pub fn LibraryAccess(libraries: Vec<VirtualFolderInfo>, policy: UserPolicy) -> impl IntoView {
    let text = expect_context::<Translations>();
    let all = policy.enable_all_folders;
    let enabled = enabled_folders(&policy);
    let boxes = libraries
        .into_iter()
        .filter_map(|library| Some((library.item_id?, library.name.unwrap_or_default())))
        .map(|(id, name)| {
            let ticked = enabled.iter().any(|enabled| same_id(enabled, &id));
            view! {
                <label class="settings-toggle">
                    <input type="checkbox" name="folder" value=id checked=ticked/>
                    {name}
                </label>
            }
        })
        .collect_view();
    view! {
        <fieldset class="access">
            <legend>{text.get("HeaderLibraryAccess")}</legend>
            <label class="settings-toggle">
                <input type="checkbox" name="all-folders" value="true" checked=all/>
                {text.get("OptionEnableAccessToAllLibraries")}
            </label>
            <p class="settings-hint">{text.get("HeaderLibraries")}</p>
            {boxes}
            <p class="settings-hint">{text.get("LibraryAccessHelp")}</p>
        </fieldset>
    }
}

/// The ids in `policy`'s list, as text.
fn enabled_folders(policy: &UserPolicy) -> Vec<String> {
    policy
        .enabled_folders
        .iter()
        .flatten()
        .map(ToString::to_string)
        .collect()
}

/// Writes the posted choice into `policy`.
pub fn apply(policy: &mut UserPolicy, form: &PostedForm) {
    policy.enable_all_folders = form.has("all-folders");
    let folders: Vec<JfGuid> = if policy.enable_all_folders {
        Vec::new()
    } else {
        form.values("folder")
            .filter_map(|id| id.parse::<JfGuid>().ok())
            .collect()
    };
    policy.enabled_folders = Some(folders);
}

/// Whether two ids name the same item (with or without dashes, any case).
fn same_id(left: &str, right: &str) -> bool {
    let plain = |id: &str| id.replace('-', "").to_ascii_lowercase();
    plain(left) == plain(right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posted_access_lands_in_the_policy() {
        let id = "0123456789abcdef0123456789abcdef";
        let mut policy = UserPolicy::default();
        apply(
            &mut policy,
            &PostedForm::parse(&format!("folder={id}&folder=junk")),
        );
        assert!(!policy.enable_all_folders);
        assert_eq!(enabled_folders(&policy).len(), 1, "the junk id is dropped");
        apply(
            &mut policy,
            &PostedForm::parse(&format!("all-folders=true&folder={id}")),
        );
        assert!(policy.enable_all_folders);
        assert_eq!(
            policy.enabled_folders,
            Some(Vec::new()),
            "all libraries need no list"
        );
        assert!(same_id("01234567-89ab-cdef-0123-456789ABCDEF", id));
    }
}
