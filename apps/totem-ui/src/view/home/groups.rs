//! Light groups use the same controls and device commands as individual lamps.
use super::*;
use crate::devices::command::DeviceAction;
use crate::devices::model::Detail;
use crate::state::LightGroupEditor;
use rune::TextEdit;
use std::collections::BTreeSet;

pub(super) fn dimmable(s: &State, thing: &ThingRecord) -> bool {
    accepts_schema(thing, "brightness") && accepts_schema(thing, "switch")
        && !accepts_schema(thing, "outlet") && !accepts_schema(thing, "fan")
        && crate::devices::view_for(s, thing).kind == DeviceKind::Light
}

pub(super) fn dialogs(s: &State, k: &Kit, window_w: f32, overlays: &mut Vec<El>) {
    let draft = &s.group_editor;
    let width = (window_w - 30.0).clamp(260.0, 400.0);
    if draft.adding {
        let actions = col().w_full().px(16.0).pb(18.0).gap(12.0)
            .child(Button::new("Add Accessory").variant(ButtonVariant::GhostMuted)
                .on_press_tx(|s: &mut State, tx| {
                    s.group_editor.adding = false;
                    dispatch(s, Msg::Manage(crate::manage::ManageMsg::ShowList), tx);
                }).build(k).key("home-add-accessory"))
            .child(Button::new("Group Lights").variant(ButtonVariant::GhostMuted)
                .on_press_tx(|s: &mut State, tx| {
                    tx.instant();
                    s.group_editor = LightGroupEditor { open: true, ..Default::default() };
                }).build(k).key("home-create-group"));
        Dialog::new("home-add-menu", "Add to Home").open(true).fit().width(width)
            .on_close(|s: &mut State| s.group_editor.adding = false)
            .child(actions).build(k, overlays);
    }
    if !draft.open { return; }
    let mut list = col().w_full().gap(3.0).max_h(285.0).scroll(ScrollSpec::default());
    let mut choices = BTreeSet::new();
    for t in &s.things {
        if !s.is_home_row(t) || !dimmable(s, t) { continue; }
        let path = &t.primary_path;
        if s.saved_groups().is_some_and(|groups| groups.iter().any(|(n, paths)|
            Some(n) != draft.original.as_ref() && paths.contains(path))) { continue; }
        choices.insert((s.room_label_of(path), s.device_name(path), path.clone()));
    }
    let missing: Vec<_> = draft.members.iter().filter(|p| !choices.iter().any(|(_,_,path)| path == *p)).cloned().collect();
    for path in missing {
        choices.insert(("Unavailable".to_owned(), s.device_name(&path), path));
    }
    for (room, name, path) in choices {
        let checked = draft.members.contains(&path);
        list = list.child(row().key(format!("group-choice-{path}")).w_full().min_h(48.0)
            .px(12.0).center_y().radius(13.0).gap(8.0).role("checkbox")
            .label(format!("{name}, {room}")).checked(checked).focusable(true)
            .fill(if checked { k.c.icon_accent.alpha(0.13) } else { k.c.layer_02 })
            .hover(k.c.hover)
            .on_press_tx(move |s: &mut State, tx| {
                tx.instant();
                if !s.group_editor.members.remove(&path) { s.group_editor.members.insert(path.clone()); }
            })
            .child(col().grow(1.0).min_w(0.0)
                .child(text(name).font(k.ty.ui_medium).color(k.c.text_base).truncate())
                .child(text(room).font(k.ty.text_xsmall).color(k.c.text_muted).truncate()))
            .child(el().size(22.0,22.0).radius(11.0).center()
                .border(1.0, if checked { k.c.icon_accent } else { k.c.icon_muted })
                .children(checked.then(|| el().size(14.0,14.0).radius(7.0).fill(k.c.icon_accent)))));
    }
    let edit = draft.original.is_some();
    let hint = if draft.name.text.trim().chars().count() > 48 {
        "Use 48 characters or fewer."
    } else if !s.group_ready() && draft.members.len() >= 2 && !draft.name.text.trim().is_empty() {
        "Choose another group name."
    } else {
        "Choose at least two ungrouped lights. Custom groups are saved on this device."
    };
    let content = col().w_full().px(16.0).pb(16.0).gap(12.0)
        .child(TextInput::new(&draft.name).label("Group name").placeholder("Group name")
            .on_edit(|s: &mut State| &mut s.group_editor.name).build(k).key("group-name"))
        .child(text(hint).w_full().wrap().font(k.ty.text_xsmall).color(k.c.text_muted))
        .child(list)
        .child(row().w_full().center_y().justify_between()
            .children(edit.then(|| Button::new("Ungroup").variant(ButtonVariant::GhostMuted)
                .on_press_tx(|s: &mut State, tx| dispatch(s, Msg::UngroupLights, tx)).build(k).key("group-remove")))
            .child(Button::new(if edit { "Save" } else { "Create Group" }).disabled(!s.group_ready())
                .on_press_tx(|s: &mut State, tx| dispatch(s, Msg::SaveLightGroup, tx)).build(k).key("group-save")));
    Dialog::new("light-group-editor", if edit { "Edit Group" } else { "Group Lights" })
        .open(true).fit().width(width)
        .on_close(|s: &mut State| s.group_editor = LightGroupEditor::default())
        .child(content).build(k, overlays);
}

pub(super) fn tile(s: &State, k: &Kit, name: &str, items: &[&ThingRecord], width: f32, saved: Option<&BTreeSet<String>>) -> El {
    let key = if saved.is_some() { format!("custom-{name}") } else { format!("room-{name}") };
    let title = if saved.is_some() { name.to_owned() }
        else if s.selected_room.is_some() { "Lights".to_owned() }
        else { title_case_word(name) };
    let count = saved.map_or(items.len(), BTreeSet::len);
    let open = s.expanded_groups.contains(&key);
    let mut paths = Vec::new();
    let mut lit = 0;
    let mut level = 0.0;
    let mut color = true;
    let mut white = true;
    for thing in items {
        let view = crate::devices::view_for(s, thing);
        if !view.operable() { continue; }
        let path = &thing.primary_path;
        if let Detail::Light(l) = view.detail {
            color &= l.supports_color;
            white &= l.supports_ct;
        } else {
            color = false;
            white = false;
        }
        if s.latest_value(path, "switch@1").and_then(|v| v["on"].as_bool()) == Some(true) {
            lit += 1;
            level += dimmer_level(s, path);
        }
        paths.push(path.clone());
    }
    let on = lit > 0;
    let ink = if on { super::super::rgb(0x24201c) } else { k.c.text_base };
    let muted = if on { super::super::rgb(0x74695e) } else { k.c.text_muted };
    let gold = super::super::rgb(0xff9b10);
    let disabled = paths.is_empty() || s.showing_stale_state();
    let enabled = |el: El| if disabled { el.opacity(0.48).inert() } else { el };
    let mut status = if on { format!("{lit} of {count} on") } else { format!("{count} lights off") };
    if count != paths.len() { status = format!("{lit} on, {} offline", count - paths.len()); }
    let errors = items.iter().filter(|t| s.devices.failures.contains_key(&t.primary_path)).count();
    if errors > 0 { status.push_str(", check lights"); }
    let toggle = key.clone();
    let details = row().key(format!("group-details-{key}")).role("button").expanded(open)
        .label(format!("{title}, {status}. Individual lights")).focusable(true)
        .grow(1.0).min_w(0.0).gap(12.0).center_y()
        .on_press_tx(move |s: &mut State, tx| {
            tx.instant();
            if !s.expanded_groups.remove(&toggle) { s.expanded_groups.insert(toggle.clone()); }
        })
        .child(el().size(48.0,48.0).radius(24.0).center().fill(if on {gold.alpha(0.16)} else {k.c.layer_02})
            .child(icon(&BULB,29.0).color(if on {gold} else {muted})))
        .child(col().grow(1.0).min_w(0.0).gap(3.0)
            .child(row().w_full().center_y().gap(5.0)
                .child(text(title.clone()).font(TextStyle::new(20.0,650.0).lh(25.0).tracking(-0.5)).color(ink).shrink().truncate())
                .child(icon(if open {&icons::CHEVRON_DOWN} else {&icons::CHEVRON_RIGHT},14.0).color(muted)))
            .child(text(status).font(k.ty.ui_medium).color(muted).truncate()));
    let power_key = if saved.is_some() { format!("power-{key}") } else { format!("room-lights-{name}") };
    let switch = power_switch(k, power_key, title.clone(), paths.clone(), on);
    let pad = if k.narrow { 16.0 } else { 20.0 };
    let display_level = s.group_drag.as_ref().filter(|(id, _)| id == &key)
        .map_or_else(|| level / lit.max(1) as f32, |(_, level)| *level);
    let dimmer = dimmer_pill(k, k.dark && !on, DimmerTarget::Group(&key, &paths), &title,
        display_level, (width - 2.0*pad - 2.0).max(64.0), Some(gold));
    let card = col().key(format!("group-tile-{key}")).w_full().padding(pad).gap(16.0).radius(24.0)
        .fill(if on { super::super::rgb(0xfffdf9) } else { k.c.layer_01 })
        .child(row().w_full().center_y().gap(10.0).child(details).child(enabled(switch)))
        .child(enabled(dimmer));
    let mut result = col().key(format!("room-group-{key}")).w_full().gap(12.0).child(card);
    if open {
        if !disabled && (color || white) {
            result = result.child(palette(k, &key, &paths, color, white));
        }
        if let Some(members) = saved {
            let selected = members.clone();
            result = result.child(Button::new("Edit Group").variant(ButtonVariant::GhostMuted)
                .on_press(move |s: &mut State| {
                    s.group_editor = LightGroupEditor {
                        open: true, name: TextEdit::new(&title), original: Some(title.clone()),
                        members: selected.clone(), ..Default::default()
                    };
                }).build(k).key(format!("edit-{key}")));
        }
        if !items.is_empty() {
            result = result.child(light_grid(s, k, &key, items, width));
        }
    }
    result
}

fn palette(k: &Kit, key: &str, paths: &[String], color: bool, white: bool) -> El {
    let apply = |action: DeviceAction| {
        let members = paths.to_vec();
        move |s: &mut State, tx: &mut rune::Tx| {
            for path in &members { controls_devices::send(path, action.clone())(s, tx); }
        }
    };
    let mut controls = row().key(format!("palette-{key}")).w_full().gap(10.0).padding(12.0)
        .flex_wrap().center_y().radius(18.0).fill(k.c.layer_01);
    if white {
        for (label, kelvin) in controls_devices::WHITES {
            controls = controls.child(Button::new(label).variant(ButtonVariant::GhostMuted)
                .on_press_tx(apply(DeviceAction::SetColorTemp(kelvin))).build(k).key(format!("{key}-{kelvin}")));
        }
    }
    if color {
        for (label, hue, scale) in controls_devices::SWATCHES {
            controls = controls.child(el().key(format!("{key}-{label}")).role("button")
                .label(label).focusable(true).size(32.0,32.0).radius(16.0)
                .fill(rune_theme_opencode::scale(scale, false, 9))
                .on_press_tx(apply(DeviceAction::SetColor { hue, saturation: 1.0 })));
        }
    }
    controls
}
