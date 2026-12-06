//! The menu for a page, built from CEF's context menu parameters. Those parameters are
//! valid only during CEF's callback, so what the menu needs later is copied into a
//! `PageMenu`.

use super::*;

/// What a page menu needs after CEF's parameters are gone: CEF's context menu
/// parameters are valid only during the callback.
#[derive(Clone)]
pub(in crate::shell) struct PageMenu {
    pub(super) browser: Browser,
    pub(super) frame: Option<Frame>,
    pub(super) link: String,
    /// The image, video or audio address.
    pub(super) source: String,
    pub(super) selection: String,
    pub(super) misspelled: String,
    pub(super) page_url: String,
    /// Where the pointer was, in the page (for "Inspect").
    pub(super) point: Point,
    /// The right-clicked element is an image (`source` is its address).
    pub(super) image: bool,
    /// The tab the page belongs to.
    pub(super) tab: TabId,
    /// Where the tab lives for plugins: only those it exists for get anything from its
    /// menu (`plugin_hosts::sees`).
    pub(super) scope: Scope,
}

/// Opens the menu for a page from CEF's context menu parameters.
pub(in crate::shell) fn open_page_menu(
    w: WindowId,
    browser: &Browser,
    frame: Option<&Frame>,
    params: &ContextMenuParams,
) {
    let string = |s: CefStringUserfree| CefString::from(&s).to_string();
    let type_flags = cef::sys::cef_context_menu_type_flags_t::from(params.type_flags()).0;
    let edit = cef::sys::cef_context_menu_edit_state_flags_t::from(params.edit_state_flags()).0;
    let has = |flag: cef::sys::cef_context_menu_type_flags_t| type_flags & flag.0 != 0;
    let can = |flag: cef::sys::cef_context_menu_edit_state_flags_t| edit & flag.0 != 0;
    let media_type = params.media_type();
    let link = string(params.link_url());
    let source = string(params.source_url());
    let selection = string(params.selection_text());
    let misspelled = string(params.misspelled_word());
    let page_url = string(params.page_url());
    let mut suggestions = CefStringList::new();
    params.dictionary_suggestions(Some(&mut suggestions));
    let (x, y) = (params.xcoord(), params.ycoord());

    use cef::sys::cef_context_menu_edit_state_flags_t as E;
    use cef::sys::cef_context_menu_type_flags_t as T;
    let image = media_type == ContextMenuMediaType::IMAGE;
    let media =
        media_type == ContextMenuMediaType::VIDEO || media_type == ContextMenuMediaType::AUDIO;
    let id = browser.identifier();
    let (engine, containers, keymap, throwaway, view, tab) = with_shell(|s| {
        let tab = s
            .entries
            .iter()
            .find(|(_, e)| e.browser.as_ref().is_some_and(|b| b.identifier() == id));
        (
            default_engine(s).name.to_string(),
            container_choices(s),
            s.keymap.clone(),
            s.throwaway,
            tab.and_then(|(id, e)| Some((*id, e.view.clone()?))),
            tab.map(|(&id, e)| {
                let active = s.win(w).tabs.active() == Some(id);
                let scope = s.containers.plugin_scope(e.session);
                (e.loading, e.can_go_back, e.can_go_forward, active, scope)
            }),
        )
    });
    let Some((loading, can_go_back, can_go_forward, active, scope)) = tab else {
        return eprintln!("error: context menu for a browser that is not a tab");
    };
    let mut facts = Facts::default();
    facts
        .set("link", has(T::CM_TYPEFLAG_LINK) && !link.is_empty())
        .set("link.web", is_web(&link))
        .set("image", image)
        .set("image.web", image && is_web(&source))
        .set(
            "image.has_address",
            image && !source.is_empty() && !source.starts_with("data:"),
        )
        .set(
            "image.copyable",
            image
                && (is_web(&source)
                    || source
                        .get(..11)
                        .is_some_and(|s| s.eq_ignore_ascii_case("data:image/"))),
        )
        .set("media", media)
        .set("media.web", media && is_web(&source))
        .set(
            "media.has_address",
            media && !source.is_empty() && !source.starts_with("blob:"),
        )
        .set(
            "media.noun",
            if media_type == ContextMenuMediaType::AUDIO {
                "audio"
            } else {
                "video"
            },
        )
        .set(
            "selection",
            has(T::CM_TYPEFLAG_SELECTION) && !selection.trim().is_empty(),
        )
        .set(
            "selection.text",
            menus::shorten(&selection, MENU_SELECTION_CHARS),
        )
        .set("editable", has(T::CM_TYPEFLAG_EDITABLE))
        .set("misspelled", !misspelled.is_empty())
        .set("can_undo", can(E::CM_EDITFLAG_CAN_UNDO))
        .set("can_redo", can(E::CM_EDITFLAG_CAN_REDO))
        .set("can_cut", can(E::CM_EDITFLAG_CAN_CUT))
        .set("can_copy", can(E::CM_EDITFLAG_CAN_COPY))
        .set("can_paste", can(E::CM_EDITFLAG_CAN_PASTE))
        .set("can_delete", can(E::CM_EDITFLAG_CAN_DELETE))
        .set("can_select_all", can(E::CM_EDITFLAG_CAN_SELECT_ALL))
        .set("can_go_back", can_go_back)
        .set("can_go_forward", can_go_forward)
        .set("loading", loading)
        .set("page.has_address", !page_url.is_empty())
        .set("page.has_source", omnibox::view_source(&page_url).is_some())
        .set("page.active", active)
        .set("search.engine", engine)
        .set("containers", !containers.is_empty());
    let data = MenuData {
        suggestions: suggestions
            .into_iter()
            .take(MAX_SPELLING_SUGGESTIONS)
            .collect(),
        containers,
        keymap,
        plugins: plugin_menus(&[scope]),
        ..Default::default()
    };
    let mut contexts = menus::page_contexts(&facts, throwaway);
    let mut built = menus::build(&contexts, &facts, &data);
    // Something with nothing to offer (an inline image without an address): the page's
    // own entries rather than no menu at all.
    if built.items.is_empty() {
        facts
            .set("link", false)
            .set("image", false)
            .set("media", false);
        contexts = menus::page_contexts(&facts, throwaway);
        built = menus::build(&contexts, &facts, &data);
    }
    let Some((tab_id, view)) = view else {
        return eprintln!("error: context menu for a tab that has no view");
    };
    let page = PageMenu {
        browser: browser.clone(),
        frame: frame.cloned(),
        link,
        source,
        selection,
        misspelled,
        page_url,
        point: Point { x, y },
        image,
        tab: tab_id,
        scope,
    };
    show_menu(
        w,
        MenuSubject::Page(Box::new(page)),
        built,
        contexts[0],
        Anchor {
            view: View::from(&view),
            x,
            y,
            opener: Opener::Tab(tab_id),
            keep_focus: false,
        },
    );
}
