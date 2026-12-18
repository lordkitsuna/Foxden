//! `AccessList`: an "access to all, or to the ticked ones" fieldset of a
//! user's policy, as jellyfin-web's `AccessContainer`: libraries
//! (`EnableAllFolders`, `EnabledFolders`) on the add-user and access
//! pages, devices (`EnableAllDevices`, `EnabledDevices`) on the access
//! page, deletion (`EnableContentDeletion`,
//! `EnableContentDeletionFromFolders`) on the profile page. The policy is kept as JSON, as the server answers it.

use leptos::prelude::*;
use serde_json::Value;

use crate::config_form::Choice;
use crate::posted_form::PostedForm;
use crate::rich_text::RichText;
use crate::translations::Translations;

/// One fieldset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessList {
    pub legend: &'static str,
    pub all_label: &'static str,
    pub help: Option<&'static str>,
    /// The policy's "all" flag.
    pub all_key: &'static str,
    /// The policy's list of ids.
    pub list_key: &'static str,
    /// What can be ticked: ids and names.
    pub entries: Vec<Choice>,
}

/// The fieldset of `list`, ticked as `policy` says.
#[component]
pub fn AccessFieldset(list: AccessList, policy: Value) -> impl IntoView {
    let text = expect_context::<Translations>();
    let all = policy
        .get(list.all_key)
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let enabled: Vec<String> = policy
        .get(list.list_key)
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let list_key = list.list_key;
    let boxes = list
        .entries
        .into_iter()
        .map(|entry| {
            let ticked = enabled.iter().any(|id| same_id(id, &entry.value));
            view! {
                <label class="settings-toggle">
                    <input type="checkbox" name=list_key value=entry.value checked=ticked/>
                    {entry.label}
                </label>
            }
        })
        .collect_view();
    view! {
        <fieldset class="access">
            <legend>{text.get(list.legend)}</legend>
            <label class="settings-toggle">
                <input type="checkbox" name=list.all_key value="true" checked=all/>
                {text.get(list.all_label)}
            </label>
            {boxes}
            {list.help.map(|help| view! { <p class="settings-hint"><RichText text=text.get(help)/></p> })}
        </fieldset>
    }
}

/// The library fieldset over `libraries` (ids and names).
pub fn libraries(entries: Vec<Choice>) -> AccessList {
    AccessList {
        legend: "HeaderLibraryAccess",
        all_label: "OptionEnableAccessToAllLibraries",
        help: Some("LibraryAccessHelp"),
        all_key: "EnableAllFolders",
        list_key: "EnabledFolders",
        entries,
    }
}

/// The device fieldset over `devices` (ids and names).
pub fn devices(entries: Vec<Choice>) -> AccessList {
    AccessList {
        legend: "HeaderDeviceAccess",
        all_label: "OptionEnableAccessFromAllDevices",
        help: Some("DeviceAccessHelp"),
        all_key: "EnableAllDevices",
        list_key: "EnabledDevices",
        entries,
    }
}

/// The deletion fieldset over `libraries` (ids and names): where the
/// user may delete media. Its hint says that a locked server (Phase 29)
/// deletes collections and playlists only.
pub fn deletion(entries: Vec<Choice>) -> AccessList {
    AccessList {
        legend: "HeaderAllowMediaDeletionFrom",
        all_label: "AllLibraries",
        help: Some("FoxdenMediaDeletionHint"),
        all_key: "EnableContentDeletion",
        list_key: "EnableContentDeletionFromFolders",
        entries,
    }
}

/// Writes the posted choice of `list` into `policy`: all, or the ticked
/// ids among its entries.
pub fn apply(list: &AccessList, policy: &mut Value, form: &PostedForm) {
    let Some(policy) = policy.as_object_mut() else {
        return;
    };
    let all = form.has(list.all_key);
    let ticked: Vec<Value> = if all {
        Vec::new()
    } else {
        form.values(list.list_key)
            .filter(|id| list.entries.iter().any(|entry| entry.value == *id))
            .map(|id| Value::String(id.to_owned()))
            .collect()
    };
    policy.insert(list.all_key.to_owned(), Value::Bool(all));
    policy.insert(list.list_key.to_owned(), Value::Array(ticked));
}

/// Whether two ids name the same thing (with or without dashes, any case).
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
        let list = libraries(vec![Choice {
            value: id.to_owned(),
            label: "Movies".to_owned(),
        }]);
        let mut policy = serde_json::json!({"EnableAllFolders": true, "Other": 1});
        apply(
            &list,
            &mut policy,
            &PostedForm::parse(&format!("EnabledFolders={id}&EnabledFolders=junk")),
        );
        assert_eq!(
            policy,
            serde_json::json!({"EnableAllFolders": false, "EnabledFolders": [id], "Other": 1}),
            "only listed ids are kept"
        );
        apply(
            &list,
            &mut policy,
            &PostedForm::parse("EnableAllFolders=true"),
        );
        assert_eq!(policy["EnabledFolders"], serde_json::json!([]));
        assert!(same_id("01234567-89ab-cdef-0123-456789ABCDEF", id));
    }
}
