//! The browser's side of themes (ADR 0029): which theme and which overrides the
//! settings hold, how they resolve into a look, and how a look becomes the custom
//! properties the UI page sets on its documents.
//!
//! The tokens, the `theme.json` parser and the rules are the `theme` crate's, shared
//! with the package checks and theme authors' tools. This module adds what only the
//! browser needs: the user's overrides as the top layer, the migration of the
//! appearance settings that existed before themes, and the serialisation of a look into
//! CSS. Values reach the page only as text this module writes from typed values, never
//! as text from a theme.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};
use theme::builtin::{ACCENTS, DEFAULT_ID};
use theme::layout::Layout;
use theme::{Colour, Font, Look, Other, Refusal, Rgba, Theme, Token, Tokens, Value, Variant};

/// The interface's main colour as the appearance settings name it: the theme's own, or
/// one of the accent swatches (`theme::builtin::ACCENTS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Accent {
    /// The chosen theme's accent: no override.
    #[default]
    Theme,
    Blue,
    Green,
    Purple,
    Orange,
    Pink,
    Graphite,
}

impl Accent {
    /// The swatches, in the order the settings show them.
    pub const SWATCHES: [Accent; 6] = [
        Accent::Blue,
        Accent::Green,
        Accent::Purple,
        Accent::Orange,
        Accent::Pink,
        Accent::Graphite,
    ];

    /// The swatch's colours; `None` for the theme's own accent. The names are the same
    /// as the swatches', which a test checks, so the lookup cannot miss.
    pub fn swatch(self) -> Option<theme::builtin::Accent> {
        let name = match self {
            Accent::Theme => return None,
            Accent::Blue => "blue",
            Accent::Green => "green",
            Accent::Purple => "purple",
            Accent::Orange => "orange",
            Accent::Pink => "pink",
            Accent::Graphite => "graphite",
        };
        ACCENTS.into_iter().find(|a| a.name == name)
    }
}

/// How much room the interface takes, as the appearance settings name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Density {
    Compact,
    #[default]
    Normal,
    Spacious,
}

impl Density {
    fn token(self) -> theme::Density {
        match self {
            Density::Compact => theme::Density::Compact,
            Density::Normal => theme::Density::Regular,
            Density::Spacious => theme::Density::Spacious,
        }
    }
}

/// How round the interface's corners are, as the appearance settings name it: the
/// theme's own radii (`Normal`), or the square or round ones of before themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Corners {
    Square,
    #[default]
    Normal,
    Round,
}

/// The radii (`radius-s`, `radius-m`, `radius-l`) of square and round corners: the
/// values `appearance.css` gave them before themes existed. Round corners left the
/// small radius alone.
const SQUARE: [Option<f64>; 3] = [Some(4.0), Some(4.0), Some(6.0)];
const ROUND: [Option<f64>; 3] = [None, Some(14.0), Some(22.0)];
const RADII: [Other; 3] = [Other::RadiusS, Other::RadiusM, Other::RadiusL];

/// One choice of the appearance controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Accent(Accent),
    Density(Density),
    Corners(Corners),
    Glass(bool),
}

/// What the appearance controls show as chosen in one variant. `None` where the
/// overrides hold values from the theme editor that no choice of the control gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Appearance {
    pub accent: Option<Accent>,
    pub density: Density,
    pub corners: Option<Corners>,
    pub glass: bool,
}

/// The user's overrides of the chosen theme, per variant: the top layer of the look.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
// Tokens are a map from the theme crate's catalog to values.
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(default, deny_unknown_fields)]
pub struct Overrides {
    #[cfg_attr(test, ts(type = "Record<string, string>"))]
    pub dark: Tokens,
    #[cfg_attr(test, ts(type = "Record<string, string>"))]
    pub light: Tokens,
}

impl Overrides {
    /// The overrides of `variant`.
    pub fn get(&self, variant: Variant) -> &Tokens {
        match variant {
            Variant::Dark => &self.dark,
            Variant::Light => &self.light,
        }
    }

    fn get_mut(&mut self, variant: Variant) -> &mut Tokens {
        match variant {
            Variant::Dark => &mut self.dark,
            Variant::Light => &mut self.light,
        }
    }

    /// Sets `token` in `variant` to `value`, or removes its override with `None`.
    /// Fails when the value is not of the token's type or range; the rules are the
    /// caller's to check, over the theme the overrides apply to.
    pub fn set(
        &mut self,
        variant: Variant,
        token: Token,
        value: Option<Value>,
    ) -> Result<(), String> {
        match value {
            Some(value) => self.get_mut(variant).set(token, value),
            None => {
                self.get_mut(variant).remove(token);
                Ok(())
            }
        }
    }

    /// Sets `token` in both variants, or removes it with `None`.
    fn set_both(&mut self, token: Token, value: Option<Value>) -> Result<(), String> {
        for variant in Variant::ALL {
            self.set(variant, token, value.clone())?;
        }
        Ok(())
    }

    /// What the appearance controls show in `variant`, with these overrides over
    /// `base`, the chosen theme's look of that variant.
    pub fn appearance(&self, base: &Look, variant: Variant) -> Appearance {
        let tokens = self.get(variant);
        let accent = match tokens.get(Token::Colour(Colour::Accent)) {
            None => Some(Accent::Theme),
            Some(Value::Colour(c)) => Accent::SWATCHES
                .into_iter()
                .find(|a| a.swatch().is_some_and(|s| s.colour(variant) == *c)),
            Some(_) => None,
        };
        let look = base.clone().with(tokens);
        let density = match look.density() {
            theme::Density::Compact => Density::Compact,
            theme::Density::Regular => Density::Normal,
            theme::Density::Spacious => Density::Spacious,
        };
        let radii = RADII.map(|r| match tokens.get(Token::Other(r)) {
            Some(Value::Number(n)) => Some(*n),
            _ => None,
        });
        let corners = match radii {
            [None, None, None] => Some(Corners::Normal),
            radii if radii == SQUARE => Some(Corners::Square),
            radii if radii == ROUND => Some(Corners::Round),
            _ => None,
        };
        Appearance {
            accent,
            density,
            corners,
            glass: look.glass_blur() > 0.0,
        }
    }

    /// These overrides with `choice` made over the theme whose look of each variant is
    /// `base`. Only the tokens of that control change, so values set in the theme
    /// editor for other tokens stay. A choice that is the theme's own value removes
    /// the override, so the theme's value shows.
    pub fn choose(
        mut self,
        choice: Choice,
        base: impl Fn(Variant) -> Look,
    ) -> Result<Overrides, String> {
        match choice {
            Choice::Accent(accent) => {
                let token = Token::Colour(Colour::Accent);
                match accent.swatch() {
                    Some(swatch) => {
                        for variant in Variant::ALL {
                            self.set(variant, token, Some(Value::Colour(swatch.colour(variant))))?;
                        }
                    }
                    None => self.set_both(token, None)?,
                }
            }
            Choice::Density(density) => {
                let token = Token::Other(Other::Density);
                for variant in Variant::ALL {
                    let value = (base(variant).density() != density.token())
                        .then_some(Value::Density(density.token()));
                    self.set(variant, token, value)?;
                }
            }
            Choice::Corners(corners) => {
                let radii = match corners {
                    Corners::Square => SQUARE,
                    Corners::Normal => [None; 3],
                    Corners::Round => ROUND,
                };
                for (other, radius) in RADII.into_iter().zip(radii) {
                    self.set_both(Token::Other(other), radius.map(Value::Number))?;
                }
            }
            Choice::Glass(glass) => {
                // No blur turns the glass off: floating surfaces are opaque. Turned on
                // over a theme without glass, the built-in theme's blur.
                let token = Token::Other(Other::GlassBlur);
                for variant in Variant::ALL {
                    let value = match (glass, base(variant).glass_blur() > 0.0) {
                        (false, _) => Some(Value::Number(0.0)),
                        (true, true) => None,
                        (true, false) => Some(Value::Number(
                            theme::builtin::default_look(variant).glass_blur(),
                        )),
                    };
                    self.set(variant, token, value)?;
                }
            }
        }
        Ok(self)
    }

    /// These overrides with all four appearance choices made over the built-in theme,
    /// as the settings before themes held them.
    pub fn with_appearance(
        self,
        accent: Accent,
        density: Density,
        corners: Corners,
        glass: bool,
    ) -> Result<Overrides, String> {
        let base = theme::builtin::default_look;
        self.choose(Choice::Accent(accent), base)?
            .choose(Choice::Density(density), base)?
            .choose(Choice::Corners(corners), base)?
            .choose(Choice::Glass(glass), base)
    }
}

/// The settings fields that held the look before themes, which [`migrate`] turns into
/// overrides.
const OLD_FIELDS: [&str; 4] = ["accent", "density", "corners", "glass"];

/// Turns the appearance fields of settings written before themes (`accent`, `density`,
/// `corners`, `glass`) into `theme_overrides`, in the settings object `fields` before it
/// is parsed. Returns whether `fields` changed. An unknown value is dropped with a
/// warning in `rejected`, as other layout choices are; a value of the wrong type is an
/// error. When the file also holds `theme_overrides`, those win and the old fields are
/// dropped with a warning.
pub fn migrate(fields: &mut Map<String, Json>, rejected: &mut Vec<String>) -> Result<bool, String> {
    if !OLD_FIELDS.iter().any(|f| fields.contains_key(*f)) {
        return Ok(false);
    }
    let old: Vec<(&str, Json)> = OLD_FIELDS
        .iter()
        .filter_map(|f| fields.remove(*f).map(|v| (*f, v)))
        .collect();
    if fields.contains_key("theme_overrides") {
        let names: Vec<&str> = old.iter().map(|(f, _)| *f).collect();
        rejected.push(format!(
            "ignoring the old appearance fields {}: the file also holds theme overrides",
            names.join(", ")
        ));
        return Ok(true);
    }
    let mut accent = Accent::default();
    let mut density = Density::default();
    let mut corners = Corners::default();
    let mut glass = true;
    for (field, value) in old {
        let wrong = || {
            format!(
                "invalid settings: {field} must be {}",
                if field == "glass" {
                    "true or false"
                } else {
                    "a string"
                }
            )
        };
        match field {
            "glass" => glass = value.as_bool().ok_or_else(wrong)?,
            _ => {
                let Json::String(name) = &value else {
                    return Err(wrong());
                };
                let known = match field {
                    // Settings before themes had no "theme" accent; blue, their
                    // default, is the built-in theme's own accent, so it becomes no
                    // override and a theme chosen later shows its own.
                    "accent" => serde_json::from_value(value.clone())
                        .ok()
                        .filter(|a| *a != Accent::Theme)
                        .map(|a| {
                            accent = match a {
                                Accent::Blue => Accent::Theme,
                                a => a,
                            }
                        })
                        .is_some(),
                    "density" => serde_json::from_value(value.clone())
                        .map(|d| density = d)
                        .is_ok(),
                    _ => serde_json::from_value(value.clone())
                        .map(|c| corners = c)
                        .is_ok(),
                };
                if !known {
                    let what = match field {
                        "accent" => "accent colour",
                        other => other,
                    };
                    rejected.push(format!(
                        "ignoring the {what} {:?}: it is not one of the known values",
                        name.chars().take(32).collect::<String>()
                    ));
                }
            }
        }
    }
    let overrides = Overrides::default().with_appearance(accent, density, corners, glass)?;
    let json = serde_json::to_value(&overrides)
        .map_err(|e| format!("cannot migrate the appearance settings: {e}"))?;
    fields.insert("theme_overrides".to_string(), json);
    Ok(true)
}

/// Drops override values in the settings object `fields` that are not values of their
/// token, with a warning for each, so one bad value does not cost the user the rest of
/// the file. Returns whether `fields` changed. A `theme_overrides` that is not an
/// object of objects is left for the typed parse to refuse.
pub fn drop_invalid_overrides(fields: &mut Map<String, Json>, rejected: &mut Vec<String>) -> bool {
    let Some(Json::Object(overrides)) = fields.get_mut("theme_overrides") else {
        return false;
    };
    let mut changed = false;
    for variant in Variant::ALL {
        let Some(Json::Object(tokens)) = overrides.get_mut(variant.name()) else {
            continue;
        };
        tokens.retain(|name, value| {
            let problem = match Token::from_name(name) {
                None => Some(format!("{} is not a token", quoted(name))),
                Some(token) => Tokens::parse_value(token, value).err(),
            };
            if let Some(problem) = &problem {
                rejected.push(format!("ignoring the {variant} theme override: {problem}"));
                changed = true;
            }
            problem.is_none()
        });
    }
    changed
}

/// `text` for a warning: at most 32 characters, Rust-escaped.
fn quoted(text: &str) -> String {
    format!("{:?}", text.chars().take(32).collect::<String>())
}

/// The themes the user can choose: the built-in ones, valid by test. A built-in theme
/// that fails its checks is left out with a warning rather than shown broken.
pub fn installed() -> (Vec<Theme>, Vec<String>) {
    let mut themes = Vec::new();
    let mut warnings = Vec::new();
    for theme in theme::builtin::themes() {
        match theme {
            Ok(theme) => themes.push(theme),
            Err(refusal) => warnings.push(format!("a built-in theme is broken: {refusal}")),
        }
    }
    (themes, warnings)
}

/// The theme `id` of `themes`; `None` when it is not installed.
pub fn find<'a>(themes: &'a [Theme], id: &str) -> Option<&'a Theme> {
    themes.iter().find(|t| t.id == id)
}

/// The layout the window is drawn with: the chosen theme's (`chosen`, among `themes`)
/// when it is one of the browser's own themes and has one, otherwise the browser's own
/// layout `own`; always `own` in safe mode. An installed theme's layout applies only
/// once the user accepted it (ADR 0031); nothing asks for that yet, so such a layout is
/// never used.
pub fn layout_in_use<'a>(
    themes: &'a [Theme],
    chosen: &str,
    own: &'a Layout,
    safe_mode: bool,
) -> &'a Layout {
    if safe_mode {
        return own;
    }
    find(themes, chosen)
        .filter(|t| t.id.starts_with(theme::theme::BUILTIN_PREFIX))
        .and_then(|t| t.layout.as_ref())
        .unwrap_or(own)
}

/// The look of `variant`: the built-in theme, then the theme `id`, then `overrides`.
/// A theme that is not installed resolves as the default one, and overrides that break
/// a rule over this theme are left out, each with a warning, so the interface is never
/// drawn with a refused look.
pub fn resolve(
    themes: &[Theme],
    id: &str,
    overrides: &Overrides,
    variant: Variant,
) -> (Look, Vec<String>) {
    let mut warnings = Vec::new();
    let base = match find(themes, id) {
        Some(theme) => theme.look(variant),
        None => {
            warnings.push(format!(
                "the theme {} is not installed; using the default theme",
                quoted(id)
            ));
            theme::builtin::default_look(variant)
        }
    };
    let look = base.clone().with(overrides.get(variant));
    match theme::rules::check(&look) {
        Ok(()) => (look, warnings),
        Err(refusal) => {
            warnings.push(format!("ignoring the theme overrides: {refusal}"));
            (base, warnings)
        }
    }
}

/// The theme `id`'s own look of `variant`, without overrides. A theme that is not
/// installed is the default one.
pub fn theme_look(themes: &[Theme], id: &str, variant: Variant) -> Look {
    match find(themes, id) {
        Some(theme) => theme.look(variant),
        None => theme::builtin::default_look(variant),
    }
}

/// Checks `overrides` over the theme `id` in both variants: the first rule broken, or
/// `Ok`. A theme that is not installed is checked as the default one.
pub fn check(themes: &[Theme], id: &str, overrides: &Overrides) -> Result<(), Refusal> {
    for variant in Variant::ALL {
        theme::rules::check(&theme_look(themes, id, variant).with(overrides.get(variant)))?;
    }
    Ok(())
}

/// The id of the theme the browser starts with.
pub fn default_id() -> String {
    DEFAULT_ID.to_string()
}

/// An override from the theme editor: the token called `name` and its value read from
/// `text`, written as `theme.json` writes it (`"#4f7fd9"`, `12`, `[0.2, 1, 0.3, 1]`),
/// or `None` to remove the override. Refuses unknown tokens and values that are not
/// the token's; the rules are checked over the whole look by the caller.
pub fn parse_override(name: &str, text: Option<&str>) -> Result<(Token, Option<Value>), String> {
    let token = Token::from_name(name).ok_or_else(|| format!("{} is not a token", quoted(name)))?;
    let Some(text) = text else {
        return Ok((token, None));
    };
    let json: Json =
        serde_json::from_str(text).map_err(|_| format!("{token} cannot be {}", quoted(text)))?;
    Tokens::parse_value(token, &json).map(|value| (token, Some(value)))
}

/// What the theme editor shows of a token.
#[derive(Debug, Clone, PartialEq)]
pub struct EditorToken {
    pub token: Token,
    /// The value shown, overrides included, as `theme.json` writes it; `None` for a
    /// radius the look leaves to each element.
    pub value: Option<String>,
    /// The chosen theme's own value, as `theme.json` writes it.
    pub theme_value: Option<String>,
    pub overridden: bool,
}

/// The theme editor's rows for `variant`: every token of the catalog, in catalog
/// order, with the value shown and the theme's own.
pub fn editor_tokens(
    themes: &[Theme],
    id: &str,
    overrides: &Overrides,
    variant: Variant,
) -> Vec<EditorToken> {
    let base = theme_look(themes, id, variant);
    let (look, _) = resolve(themes, id, overrides, variant);
    let text = |value: Option<Value>| value.map(|v| Tokens::json_value(&v).to_string());
    Token::all()
        .map(|token| EditorToken {
            token,
            value: text(look.value(token)),
            theme_value: text(base.value(token)),
            overridden: overrides.get(variant).get(token).is_some(),
        })
        .collect()
}

/// The id an exported theme gets: `local.` and the name in lowercase ASCII letters and
/// digits, other characters made `-`. A placeholder for a local file: a theme to
/// publish gets an id under its author's domain before it is packed.
fn export_id(name: &str) -> String {
    let mut slug = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 48 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-');
    format!("local.{}", if slug.is_empty() { "theme" } else { slug })
}

/// The theme `id` with `overrides` as a `theme.json` named `name`: each variant as it
/// shows (overrides that break a rule left out, as on screen), written as its
/// difference from the built-in theme. Returns the file's name and text, after reading
/// the text back as any imported theme is read, so a file the browser would refuse is
/// never written; a name that breaks the name rules is refused that way.
pub fn export(
    themes: &[Theme],
    id: &str,
    overrides: &Overrides,
    name: &str,
) -> Result<(String, String), String> {
    let id_out = export_id(name);
    let variant = |variant| {
        let (look, _) = resolve(themes, id, overrides, variant);
        Some(look.difference(&theme::builtin::default_look(variant)))
    };
    let exported = Theme {
        schema: theme::theme::SCHEMA,
        id: id_out.clone(),
        name: name.to_string(),
        dark: variant(Variant::Dark),
        light: variant(Variant::Light),
        // The chosen theme's own arrangement of the window goes with its colours.
        layout: themes
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.layout.clone()),
    };
    let text = exported.to_json()?;
    Theme::parse(&text).map_err(|e| format!("cannot export the theme: {e}"))?;
    let file = format!("{}.theme.json", id_out.trim_start_matches("local."));
    Ok((file, text))
}

/// A colour with alpha as it shows over the opaque `background`, made opaque.
fn shown(colour: Rgba, background: Rgba) -> Rgba {
    let [r, g, b] = colour.over(background).map(|c| c.round() as u8);
    Rgba::rgb(r, g, b)
}

/// DevTools' design tokens for `look`, as a style sheet to follow
/// `ui/devtools-theme.css`, which holds the built-in theme's values: empty for the
/// built-in look, so DevTools look exactly as that file says. For any other look, the
/// same roles are derived from the look's ground, surface, text and accent, in the
/// proportions the file's values have to the built-in ones. The selector outweighs the
/// file's (`:root.theme-with-dark-background`); the browser emulates the colour scheme
/// of the look's variant, so the file's own rules for it apply below these.
pub fn devtools_sheet(look: &Look) -> String {
    if *look == theme::builtin::default_look(look.variant) {
        return String::new();
    }
    let ground = look.colour(Colour::Ground);
    let surface = look.colour(Colour::Surface);
    let accent = shown(look.colour(Colour::Accent), surface);
    let text = shown(look.colour(Colour::Text), surface);
    let text_2 = shown(look.colour(Colour::Text2), surface);
    let text_3 = shown(look.colour(Colour::Text3), surface);
    let white = Rgba::rgb(255, 255, 255);
    let roles: Vec<(&str, Rgba)> = match look.variant {
        Variant::Light => {
            let panel = ground.mix(surface, 0.4);
            let primary = accent.mix(text, 0.15);
            let tonal = surface.mix(accent, 0.18);
            let on_tonal = accent.mix(text, 0.6);
            let tonal_outline = surface.mix(accent, 0.45);
            let select = surface.mix(accent, 0.3);
            vec![
                ("cdt-base-container", surface),
                ("cdt-base", surface),
                ("base", surface),
                ("base-container", panel),
                ("base-container-elevated", surface),
                ("omnibox-container", panel),
                ("header-container", ground),
                ("neutral-container", ground),
                ("surface", surface),
                ("surface1", surface.mix(accent, 0.03)),
                ("surface2", surface.mix(accent, 0.05)),
                ("surface3", surface.mix(accent, 0.07)),
                ("surface4", surface.mix(accent, 0.08)),
                ("surface5", surface.mix(accent, 0.09)),
                ("surface-variant", ground.mix(text, 0.035)),
                ("divider", ground.mix(text, 0.055)),
                ("on-base-divider", ground.mix(text, 0.055)),
                ("divider-prominent", ground.mix(text, 0.15)),
                ("neutral-outline", ground.mix(text, 0.18)),
                ("outline", ground.mix(text, 0.45)),
                ("on-surface", text),
                ("on-base", text),
                ("on-surface-subtle", text_2),
                ("on-surface-secondary", text_2),
                ("on-surface-light", text_3),
                ("primary", primary),
                ("primary-bright", accent),
                ("inverse-primary", accent.mix(surface, 0.45)),
                ("tonal-container", tonal),
                ("on-tonal-container", on_tonal),
                ("on-surface-primary", on_tonal),
                ("tonal-outline", tonal_outline),
                ("divider-on-tonal-container", tonal_outline),
                ("gradient-primary", tonal),
                ("state-focus-ring", accent),
                ("state-focus-select", select),
                ("state-header-hover", select),
                ("state-on-header-hover", on_tonal),
                ("state-text-highlight", primary),
                ("state-ripple-primary", Rgba { a: 71, ..accent }),
            ]
        }
        Variant::Dark => {
            let panel = ground.mix(surface, 0.27);
            let elevated = surface.mix(text, 0.03);
            let primary = accent.mix(white, 0.35);
            let bright = accent.mix(white, 0.15);
            let tonal = surface.mix(accent, 0.25);
            let on_tonal = accent.mix(white, 0.8);
            vec![
                ("cdt-base-container", panel),
                ("cdt-base", surface),
                ("base", surface),
                ("base-container", panel),
                ("base-container-elevated", elevated),
                ("omnibox-container", panel),
                ("header-container", surface),
                ("neutral-container", elevated),
                ("surface", panel),
                ("surface1", panel.mix(accent, 0.04)),
                ("surface2", panel.mix(accent, 0.06)),
                ("surface3", panel.mix(accent, 0.08)),
                ("surface4", panel.mix(accent, 0.09)),
                ("surface5", panel.mix(accent, 0.1)),
                ("surface-variant", surface.mix(text, 0.06)),
                ("divider", surface.mix(text, 0.07)),
                ("on-base-divider", surface.mix(text, 0.07)),
                ("divider-prominent", surface.mix(text, 0.17)),
                ("neutral-outline", surface.mix(text, 0.25)),
                ("outline", surface.mix(text, 0.42)),
                ("on-surface", text),
                ("on-base", text),
                ("on-surface-subtle", text_2),
                ("on-surface-secondary", text_2),
                ("on-surface-light", text_3),
                ("primary", primary),
                ("primary-bright", bright),
                ("inverse-primary", accent),
                ("tonal-container", tonal),
                ("on-tonal-container", on_tonal),
                ("on-surface-primary", on_tonal),
                ("tonal-outline", accent),
                ("divider-on-tonal-container", surface.mix(accent, 0.45)),
                ("gradient-primary", tonal),
                ("state-focus-ring", bright),
                ("state-focus-select", surface.mix(accent, 0.5)),
                ("state-header-hover", tonal),
                ("state-on-header-hover", on_tonal),
                ("state-text-highlight", primary),
                ("state-ripple-primary", Rgba { a: 82, ..accent }),
            ]
        }
    };
    let mut sheet = String::from("\n:root:root:root {\n");
    for (role, colour) in roles {
        sheet.push_str(&format!("  --sys-color-{role}: {colour} !important;\n"));
    }
    sheet.push_str("}\n");
    sheet
}

/// The variant the PDF viewer is drawn in, whatever the browser's: Chromium's viewer
/// paints the space around the pages itself in a fixed dark grey (an attribute of its
/// plugin, out of reach of style sheets), so its toolbar and panels stay dark too and
/// take the chosen theme's dark look (ADR 0042).
pub const PDF_VIEWER_VARIANT: Variant = Variant::Dark;

/// The PDF viewer's appearance for `look` (the chosen theme's look of
/// [`PDF_VIEWER_VARIANT`]): a style sheet for the viewer's document that sets the
/// design tokens its toolbar, side panel, menus, dialogs and annotation tools are drawn
/// with. Only tokens declared or read on the document's root are listed: rules inside
/// the viewer's components cannot be reached from the document, so those components
/// are reached through the tokens they take from the root (the `--google-*` palette,
/// cr-elements' `--color-*` and `--cr-fallback-color-*` roles). The names are
/// Chromium's (checked against the viewer of CEF 158; the end-to-end check fails when
/// they stop applying). The selector outweighs the viewer's own `html` rules.
pub fn pdf_viewer_sheet(look: &Look) -> String {
    let ground = look.colour(Colour::Ground);
    let surface = look.colour(Colour::Surface);
    let on_ground = |c: Colour| shown(look.colour(c), ground);
    let on_surface = |c: Colour| shown(look.colour(c), surface);
    let accent = on_ground(Colour::Accent);
    let text = on_surface(Colour::Text);
    let text_2 = on_surface(Colour::Text2);
    let white = Rgba::rgb(255, 255, 255);
    // The accent as Chromium's dark sets use it on dark panels: lighter, for contrast.
    let bright = accent.mix(white, 0.35);
    let tonal = surface.mix(accent, 0.25);
    let on_tonal = accent.mix(white, 0.8);
    // State colours keep their alpha: they are laid over the toolbar and the menus.
    let hover = look.colour(Colour::FillHover);
    let pressed = look.colour(Colour::FillActive);
    let colours: Vec<(&str, Rgba)> = vec![
        // The viewer's own tokens.
        ("viewer-pdf-toolbar-background-color", ground),
        ("viewer-side-background-color", ground),
        ("viewer-border-color", on_ground(Colour::Hairline)),
        ("viewer-icon-focus-outline-color", on_ground(Colour::Focus)),
        ("viewer-icon-ink-selected-fill-color", bright),
        (
            "viewer-icon-ink-selected-background-color",
            Rgba { a: 82, ..accent },
        ),
        ("viewer-text-annotation-active-color", accent),
        (
            "viewer-text-input-selection-color",
            Rgba { a: 77, ..accent },
        ),
        // Chromium's palette, as the viewer's components use it: menu background, menu
        // text, the focused menu row, the selected side tab and the progress bar, and
        // the options of its selects.
        ("google-grey-900", surface),
        ("google-grey-200", text),
        ("google-grey-700", shown(hover, surface)),
        ("google-blue-300", bright),
        ("google-grey-900-white-4-percent", surface),
        // cr-elements' roles, which the viewer's buttons, menus and toasts read first.
        ("color-sys-state-hover", hover),
        ("color-sys-state-hover-on-subtle", hover),
        ("color-sys-state-pressed", pressed),
        ("color-sys-state-ripple-neutral-on-subtle", pressed),
        ("color-sys-state-ripple-primary", Rgba { a: 82, ..accent }),
        ("color-sys-state-focus-ring", bright),
        ("color-primary-foreground", text),
        ("color-secondary-foreground", text_2),
        ("color-link-foreground-default", bright),
        ("color-checkbox-foreground-checked", bright),
        ("color-menu-background", surface),
        ("color-menu-item-foreground", text),
        ("color-menu-separator", on_surface(Colour::Hairline)),
        ("color-toast-background", text),
        ("color-toast-foreground", surface),
        ("color-toast-button", accent),
        // cr-elements' fallbacks, which its dialogs (document properties, password)
        // use: dark values, as the rest of the viewer.
        ("cr-fallback-color-primary", bright),
        ("cr-fallback-color-on-primary", ground),
        ("cr-fallback-color-primary-container", tonal),
        ("cr-fallback-color-on-primary-container", on_tonal),
        ("cr-fallback-color-tonal-container", tonal),
        ("cr-fallback-color-on-tonal-container", on_tonal),
        ("cr-fallback-color-surface", surface),
        ("cr-fallback-color-on-surface-variant", text_2),
        ("cr-fallback-color-on-surface-subtle", text_2),
        ("cr-fallback-color-neutral-outline", surface.mix(text, 0.25)),
        ("cr-fallback-color-outline", surface.mix(text, 0.42)),
        ("cr-fallback-color-divider", on_surface(Colour::Hairline)),
        ("cr-fallback-color-inverse-surface", text),
        ("cr-fallback-color-inverse-on-surface", surface),
        ("cr-fallback-color-inverse-primary", accent),
        ("cr-fallback-color-base-container", ground),
        (
            "cr-fallback-color-neutral-container",
            surface.mix(text, 0.06),
        ),
    ];
    let mut sheet = String::from(":root:root:root {\n");
    for (name, colour) in colours {
        sheet.push_str(&format!("  --{name}: {colour} !important;\n"));
    }
    // A channel list, not a colour: the fallbacks build translucent colours from it.
    sheet.push_str(&format!(
        "  --cr-fallback-color-on-surface-rgb: {}, {}, {} !important;\n",
        text.r, text.g, text.b
    ));
    if let Some(radius) = look.radius()[1] {
        sheet.push_str(&format!(
            "  --cr-card-border-radius: {radius}px !important;\n"
        ));
    }
    sheet.push_str("}\n");
    sheet
}

/// The colours of the browser's fullscreen hint (`ui::fullscreen`) in `look`, opaque, as
/// ARGB: the surface (over the ground, should it be translucent) as its background and
/// the text as it shows on that surface.
pub fn fullscreen_hint_colours(look: &Look) -> (u32, u32) {
    let surface = shown(look.colour(Colour::Surface), look.colour(Colour::Ground));
    (
        surface.argb(),
        shown(look.colour(Colour::Text), surface).argb(),
    )
}

/// The custom property a colour token sets. The accent is `--ui-accent` because
/// several style rules use a local `--accent` for their own tone (`sitecard.css`).
fn colour_property(colour: Colour) -> String {
    match colour {
        Colour::Accent => "--ui-accent".to_string(),
        other => format!("--{}", other.name()),
    }
}

/// `look` as custom properties for the UI page's documents, `[name, value]`: every
/// colour, the text colour on the accent, the radii the look sets, the glass, the
/// shadows' strength, the spring and the font. Every value is written here from a
/// typed value.
pub fn properties(look: &Look) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Colour::ALL
        .into_iter()
        .map(|c| (colour_property(c), look.colour(c).to_string()))
        .collect();
    out.push(("--on-accent".to_string(), look.on_accent().to_string()));
    for (other, radius) in RADII.into_iter().zip(look.radius()) {
        if let Some(radius) = radius {
            out.push((format!("--{}", other.name()), format!("{radius}px")));
        }
    }
    out.push((
        "--glass-blur".to_string(),
        format!("{}px", look.glass_blur()),
    ));
    out.push((
        "--glass-opacity".to_string(),
        look.glass_opacity().to_string(),
    ));
    out.push(("--shadow-strength".to_string(), look.shadow().to_string()));
    let [x1, y1, x2, y2] = look.curve().0;
    out.push((
        "--spring".to_string(),
        format!("cubic-bezier({x1}, {y1}, {x2}, {y2})"),
    ));
    out.push(("--font".to_string(), font_family(look.font())));
    out
}

/// A `font-family` list: the theme's family quoted, then the fallbacks. Family names
/// hold only letters, digits, spaces and `-` (the `theme` crate refuses anything else),
/// so the quotes cannot be closed from inside.
fn font_family(font: &Font) -> String {
    match font {
        Font::SystemUi => "system-ui, sans-serif".to_string(),
        Font::SansSerif => "sans-serif".to_string(),
        Font::Serif => "serif".to_string(),
        Font::Family(family) => format!("\"{family}\", system-ui, sans-serif"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(json: &str) -> Map<String, Json> {
        match serde_json::from_str(json).unwrap() {
            Json::Object(map) => map,
            _ => panic!("not an object"),
        }
    }

    /// A layout that differs from the browser's own: a 300 DIP sidebar.
    fn wide_sidebar_layout() -> Layout {
        let own = theme::builtin::default_layout().unwrap();
        let text = serde_json::to_string(own.root()).unwrap();
        // The browser's own layout has its full sidebar at 272 DIP, on either side.
        assert_eq!(text.matches(r#""width":272"#).count(), 2, "{text}");
        Layout::parse(&text.replace(r#""width":272"#, r#""width":300"#)).unwrap()
    }

    fn with_layout(id: &str, layout: Option<Layout>) -> Theme {
        let mut theme = theme::builtin::default_theme();
        theme.id = id.to_string();
        theme.layout = layout;
        theme
    }

    #[test]
    fn a_built_in_themes_layout_is_used_when_it_is_chosen() {
        let own = theme::builtin::default_layout().unwrap();
        let wide = wide_sidebar_layout();
        let themes = [with_layout("builtin.wide", Some(wide.clone()))];
        assert_eq!(layout_in_use(&themes, "builtin.wide", &own, false), &wide);
    }

    #[test]
    fn safe_mode_uses_the_browsers_own_layout_whatever_the_theme() {
        let own = theme::builtin::default_layout().unwrap();
        let wide = wide_sidebar_layout();
        let themes = [with_layout("builtin.wide", Some(wide))];
        assert_eq!(layout_in_use(&themes, "builtin.wide", &own, true), &own);
    }

    #[test]
    fn the_browsers_own_layout_is_used_without_a_built_in_themes_layout() {
        let own = theme::builtin::default_layout().unwrap();
        let wide = wide_sidebar_layout();
        let themes = [
            with_layout("builtin.plain", None),
            // Not one of the browser's own: its layout waits for the user's acceptance.
            with_layout("org.example.wide", Some(wide.clone())),
            with_layout("builtin.wide", Some(wide)),
        ];
        for chosen in ["builtin.plain", "org.example.wide", "builtin.missing", ""] {
            assert_eq!(
                layout_in_use(&themes, chosen, &own, false),
                &own,
                "{chosen}"
            );
        }
    }

    #[test]
    fn every_swatch_has_its_colours_and_the_themes_accent_has_none() {
        for accent in Accent::SWATCHES {
            assert!(accent.swatch().is_some(), "{accent:?}");
        }
        assert_eq!(Accent::SWATCHES.len(), ACCENTS.len());
        assert_eq!(Accent::Theme.swatch(), None);
    }

    #[test]
    fn old_appearance_fields_become_overrides() {
        // Golden: the values `appearance.css` gave each choice before themes.
        let mut fields = object(
            r#"{"light":true,"accent":"orange","density":"spacious","corners":"square","glass":false}"#,
        );
        let mut rejected = Vec::new();
        assert_eq!(migrate(&mut fields, &mut rejected), Ok(true));
        assert_eq!(rejected, Vec::<String>::new());
        let expected = serde_json::json!({
            "dark": {"accent": "#d9822b", "radius-s": 4.0, "radius-m": 4.0, "radius-l": 6.0, "density": "spacious", "glass-blur": 0.0},
            "light": {"accent": "#c87322", "radius-s": 4.0, "radius-m": 4.0, "radius-l": 6.0, "density": "spacious", "glass-blur": 0.0},
        });
        assert_eq!(fields.get("theme_overrides"), Some(&expected));
        for field in OLD_FIELDS {
            assert!(!fields.contains_key(field), "{field}");
        }
        assert_eq!(fields.get("light"), Some(&Json::Bool(true)));

        let mut round =
            object(r#"{"accent":"blue","density":"normal","corners":"round","glass":true}"#);
        assert_eq!(migrate(&mut round, &mut rejected), Ok(true));
        let expected = serde_json::json!({
            "dark": {"radius-m": 14.0, "radius-l": 22.0},
            "light": {"radius-m": 14.0, "radius-l": 22.0},
        });
        assert_eq!(round.get("theme_overrides"), Some(&expected));
    }

    #[test]
    fn migrated_overrides_show_as_the_choices_they_came_from() {
        let accents = std::iter::once(Accent::Theme).chain(Accent::SWATCHES);
        for accent in accents {
            for density in [Density::Compact, Density::Normal, Density::Spacious] {
                for corners in [Corners::Square, Corners::Normal, Corners::Round] {
                    for glass in [true, false] {
                        let overrides = Overrides::default()
                            .with_appearance(accent, density, corners, glass)
                            .unwrap();
                        for variant in Variant::ALL {
                            let base = theme::builtin::default_look(variant);
                            assert_eq!(
                                overrides.appearance(&base, variant),
                                Appearance {
                                    accent: Some(accent),
                                    density,
                                    corners: Some(corners),
                                    glass
                                }
                            );
                        }
                    }
                }
            }
        }
        // The built-in theme's own choices are no overrides at all.
        let defaults = Overrides::default()
            .with_appearance(Accent::Theme, Density::Normal, Corners::Normal, true)
            .unwrap();
        assert_eq!(defaults, Overrides::default());
    }

    #[test]
    fn a_choice_changes_only_its_own_tokens() {
        let (themes, _) = installed();
        let base = |v| theme_look(&themes, "builtin.ember", v);
        let mut overrides = Overrides::default();
        let custom_accent = Value::Colour(theme::Rgba::rgb(0xc0, 0x40, 0x90));
        overrides
            .set(
                Variant::Dark,
                Token::Colour(Colour::Accent),
                Some(custom_accent.clone()),
            )
            .unwrap();
        overrides
            .set(
                Variant::Dark,
                Token::Other(Other::RadiusM),
                Some(Value::Number(9.0)),
            )
            .unwrap();
        // Values from the editor show as no choice of their controls.
        let shown = overrides.appearance(&base(Variant::Dark), Variant::Dark);
        assert_eq!((shown.accent, shown.corners), (None, None));
        // Density and glass leave them alone.
        let chosen = overrides
            .clone()
            .choose(Choice::Density(Density::Compact), base)
            .unwrap()
            .choose(Choice::Glass(false), base)
            .unwrap();
        assert_eq!(
            chosen.dark.get(Token::Colour(Colour::Accent)),
            Some(&custom_accent)
        );
        assert_eq!(
            chosen.dark.get(Token::Other(Other::RadiusM)),
            Some(&Value::Number(9.0))
        );
        let shown = chosen.appearance(&base(Variant::Dark), Variant::Dark);
        assert_eq!((shown.density, shown.glass), (Density::Compact, false));
        // The theme's own accent removes the override in both variants; a swatch sets
        // each variant's colour of the swatch.
        let theirs = chosen
            .clone()
            .choose(Choice::Accent(Accent::Theme), base)
            .unwrap();
        assert_eq!(theirs.dark.get(Token::Colour(Colour::Accent)), None);
        let orange = chosen.choose(Choice::Accent(Accent::Orange), base).unwrap();
        assert_eq!(
            orange.light.get(Token::Colour(Colour::Accent)),
            Some(&Value::Colour(theme::Rgba::rgb(0xc8, 0x73, 0x22)))
        );
    }

    #[test]
    fn a_choice_equal_to_the_themes_own_value_is_no_override() {
        // A theme that is compact and has no glass.
        let mut theirs = Tokens::new();
        theirs
            .set(
                Token::Other(Other::Density),
                Value::Density(theme::Density::Compact),
            )
            .unwrap();
        theirs
            .set(Token::Other(Other::GlassBlur), Value::Number(0.0))
            .unwrap();
        let base = |v| theme::builtin::default_look(v).with(&theirs);
        let compact = Overrides::default()
            .choose(Choice::Density(Density::Compact), base)
            .unwrap();
        assert_eq!(compact, Overrides::default());
        let normal = Overrides::default()
            .choose(Choice::Density(Density::Normal), base)
            .unwrap();
        assert_eq!(
            normal.dark.get(Token::Other(Other::Density)),
            Some(&Value::Density(theme::Density::Regular))
        );
        // Glass turned on over it takes the built-in theme's blur.
        let glass = Overrides::default()
            .choose(Choice::Glass(true), base)
            .unwrap();
        assert_eq!(
            glass.light.get(Token::Other(Other::GlassBlur)),
            Some(&Value::Number(
                theme::builtin::default_look(Variant::Light).glass_blur()
            ))
        );
        assert!(
            glass
                .appearance(&base(Variant::Light), Variant::Light)
                .glass
        );
    }

    #[test]
    fn editor_values_are_read_as_theme_json_writes_them() {
        let colour = parse_override("text-2", Some("\"#ffffffb8\"")).unwrap();
        assert_eq!(
            colour,
            (
                Token::Colour(Colour::Text2),
                Some(Value::Colour(theme::Rgba {
                    r: 255,
                    g: 255,
                    b: 255,
                    a: 0xb8
                }))
            )
        );
        assert_eq!(
            parse_override("radius-m", Some("12")).unwrap().1,
            Some(Value::Number(12.0))
        );
        assert_eq!(
            parse_override("accent", None).unwrap(),
            (Token::Colour(Colour::Accent), None)
        );
        // Hostile and mistaken input is refused with the token named.
        for (name, text) in [
            ("Accent", Some("\"#123456\"")),
            ("accent ", Some("\"#123456\"")),
            ("--ui-accent", Some("\"#123456\"")),
            ("accent", Some("#123456")),
            ("accent", Some("\"red\"")),
            ("accent", Some("\"#12345\"")),
            ("accent", Some("\"#123456\"; color: red")),
            ("radius-m", Some("25")),
            ("radius-m", Some("-1")),
            ("radius-m", Some("\"12px\"")),
            ("font", Some("\"Inter\\\"; }\"")),
            ("motion-curve", Some("[0.2, 1, 0.3]")),
            ("density", Some("\"normal\"")),
        ] {
            assert!(parse_override(name, text).is_err(), "{name} {text:?}");
        }
        assert!(
            parse_override("accent", Some("\"red\""))
                .unwrap_err()
                .contains("accent")
        );
    }

    #[test]
    fn the_editor_shows_every_token_with_the_themes_value_and_the_override() {
        let (themes, _) = installed();
        let mut overrides = Overrides::default();
        overrides
            .set(
                Variant::Light,
                Token::Other(Other::Shadow),
                Some(Value::Number(0.25)),
            )
            .unwrap();
        let rows = editor_tokens(&themes, "builtin.fjord", &overrides, Variant::Light);
        assert_eq!(rows.len(), Token::all().count());
        let row = |name: &str| rows.iter().find(|r| r.token.name() == name).unwrap();
        let shadow = row("shadow");
        assert!(shadow.overridden);
        assert_eq!(shadow.value.as_deref(), Some("0.25"));
        // Fjord's own light shadow (themes/fjord.json).
        assert_eq!(shadow.theme_value.as_deref(), Some("0.8"));
        let radius = row("radius-m");
        assert!(!radius.overridden);
        assert_eq!(radius.value.as_deref(), Some("12.0"));
        // The built-in theme leaves radii to each element.
        let builtin = editor_tokens(&themes, DEFAULT_ID, &Overrides::default(), Variant::Dark);
        let radius = builtin
            .iter()
            .find(|r| r.token.name() == "radius-s")
            .unwrap();
        assert_eq!(
            (radius.value.as_deref(), radius.theme_value.as_deref()),
            (None, None)
        );
    }

    #[test]
    fn an_exported_theme_reads_back_as_the_look_it_was_exported_from() {
        let (themes, _) = installed();
        let overrides = Overrides::default()
            .with_appearance(Accent::Pink, Density::Spacious, Corners::Round, false)
            .unwrap();
        for theme in &themes {
            let (file, text) = export(&themes, &theme.id, &overrides, "My Théme 2").unwrap();
            assert_eq!(file, "my-th-me-2.theme.json");
            let read = Theme::parse(&text).unwrap();
            assert_eq!(
                (read.id.as_str(), read.name.as_str()),
                ("local.my-th-me-2", "My Théme 2")
            );
            for variant in Variant::ALL {
                let (shown, _) = resolve(&themes, &theme.id, &overrides, variant);
                assert_eq!(read.look(variant), shown, "{} {variant}", theme.id);
            }
        }
        // Overrides that break a rule are left out, as they are on screen.
        let mut broken = Overrides::default();
        broken
            .set(
                Variant::Dark,
                Token::Colour(Colour::Text),
                Some(Value::Colour(theme::Rgba::rgb(0x30, 0x30, 0x30))),
            )
            .unwrap();
        let (_, text) = export(&themes, DEFAULT_ID, &broken, "Plain").unwrap();
        assert_eq!(
            Theme::parse(&text).unwrap().look(Variant::Dark),
            theme::builtin::default_look(Variant::Dark)
        );
    }

    #[test]
    fn export_names_follow_the_name_rules() {
        let (themes, _) = installed();
        let none = Overrides::default();
        for name in ["", "a\u{0}b", "line\nbreak", "e\u{301}", &"x".repeat(49)] {
            assert!(
                export(&themes, DEFAULT_ID, &none, name).is_err(),
                "{name:?}"
            );
        }
        assert_eq!(export_id("---"), "local.theme");
        assert_eq!(export_id("Dusk  Mode!"), "local.dusk-mode");
        assert_eq!(export_id("ÉTÉ"), "local.t");
        assert!(export_id(&"ab ".repeat(40)).len() <= "local.".len() + 48);
    }

    #[test]
    fn unknown_old_values_are_dropped_and_wrong_types_refused() {
        let mut fields = object(r#"{"accent":"neon","corners":"Round"}"#);
        let mut rejected = Vec::new();
        assert_eq!(migrate(&mut fields, &mut rejected), Ok(true));
        assert_eq!(rejected.len(), 2, "{rejected:?}");
        assert!(
            rejected[0].contains("accent colour \"neon\""),
            "{rejected:?}"
        );
        assert_eq!(
            fields.get("theme_overrides"),
            Some(&serde_json::json!({"dark": {}, "light": {}}))
        );
        for text in [
            r#"{"accent":5}"#,
            r#"{"glass":"no"}"#,
            r#"{"density":null}"#,
        ] {
            assert!(
                migrate(&mut object(text), &mut Vec::new()).is_err(),
                "{text}"
            );
        }
        assert_eq!(
            migrate(&mut object(r#"{"light":true}"#), &mut Vec::new()),
            Ok(false)
        );
        // Settings before themes had no "theme" accent.
        let mut rejected = Vec::new();
        assert_eq!(
            migrate(&mut object(r#"{"accent":"theme"}"#), &mut rejected),
            Ok(true)
        );
        assert_eq!(rejected.len(), 1, "{rejected:?}");
    }

    #[test]
    fn newer_overrides_win_over_old_fields() {
        let mut fields =
            object(r##"{"accent":"pink","theme_overrides":{"dark":{"accent":"#123456"}}}"##);
        let mut rejected = Vec::new();
        assert_eq!(migrate(&mut fields, &mut rejected), Ok(true));
        assert!(rejected[0].contains("accent"), "{rejected:?}");
        assert_eq!(
            fields.get("theme_overrides"),
            Some(&serde_json::json!({"dark": {"accent": "#123456"}}))
        );
        assert!(!fields.contains_key("accent"));
    }

    #[test]
    fn invalid_override_values_are_dropped_one_by_one() {
        let mut fields = object(
            r##"{"theme_overrides":{"dark":{"accent":"red","Ground":"#000000","shadow":0.5,"radius-m":99},"light":{"text":"#000000e0"}}}"##,
        );
        let mut rejected = Vec::new();
        assert!(drop_invalid_overrides(&mut fields, &mut rejected));
        assert_eq!(rejected.len(), 3, "{rejected:?}");
        assert_eq!(
            fields.get("theme_overrides"),
            Some(&serde_json::json!({"dark": {"shadow": 0.5}, "light": {"text": "#000000e0"}}))
        );
    }

    #[test]
    fn overrides_that_break_a_rule_are_left_out_of_the_look() {
        let (themes, warnings) = installed();
        assert!(warnings.is_empty(), "{warnings:?}");
        let mut overrides = Overrides::default();
        overrides
            .light
            .set(
                Token::Colour(Colour::Text),
                Value::Colour(theme::Rgba::rgb(0xf0, 0xf0, 0xf0)),
            )
            .unwrap();
        let refusal = check(&themes, DEFAULT_ID, &overrides).unwrap_err();
        assert_eq!(refusal.variant, Some(Variant::Light));
        let (look, warnings) = resolve(&themes, DEFAULT_ID, &overrides, Variant::Light);
        assert_eq!(look, theme::builtin::default_look(Variant::Light));
        assert!(
            warnings[0].starts_with("ignoring the theme overrides: light: text"),
            "{warnings:?}"
        );
        // The dark variant has no such override and resolves with it.
        let (dark, warnings) = resolve(&themes, DEFAULT_ID, &overrides, Variant::Dark);
        assert_eq!(dark, theme::builtin::default_look(Variant::Dark));
        assert!(warnings.is_empty());
    }

    #[test]
    fn a_theme_that_is_not_installed_resolves_as_the_default() {
        let (themes, _) = installed();
        let (look, warnings) = resolve(
            &themes,
            "org.example.gone",
            &Overrides::default(),
            Variant::Dark,
        );
        assert_eq!(look, theme::builtin::default_look(Variant::Dark));
        assert!(warnings[0].contains("\"org.example.gone\" is not installed"));
    }

    #[test]
    fn the_default_look_writes_the_values_of_the_style_sheets() {
        // Golden: tokens.css and appearance.css as the UI build minifies them.
        let props = properties(&theme::builtin::default_look(Variant::Dark));
        let get = |name: &str| {
            props
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("--ground"), Some("#1c1c1e"));
        assert_eq!(get("--text-2"), Some("#ffffffb8"));
        assert_eq!(get("--ui-accent"), Some("#4f7fd9"));
        // White has only 3.9:1 on `#4f7fd9`, black 5.4:1.
        assert_eq!(get("--on-accent"), Some("#000000"));
        assert_eq!(get("--accent"), None);
        assert_eq!(get("--tint-purple"), Some("#8a63c9"));
        assert_eq!(get("--radius-m"), None);
        assert_eq!(get("--glass-blur"), Some("18px"));
        assert_eq!(get("--glass-opacity"), Some("0.72"));
        assert_eq!(get("--shadow-strength"), Some("1"));
        assert_eq!(get("--spring"), Some("cubic-bezier(0.2, 0, 0, 1)"));
        assert_eq!(
            get("--font"),
            Some("\"Inter Variable\", system-ui, sans-serif")
        );
        // Every colour token has a property, and so has the text on the accent.
        assert_eq!(
            props.iter().filter(|(_, v)| v.starts_with('#')).count(),
            Colour::ALL.len() + 1
        );
    }

    #[test]
    fn set_radii_are_written_in_pixels() {
        let (themes, _) = installed();
        let fjord = find(&themes, "builtin.fjord").unwrap().look(Variant::Dark);
        let props = properties(&fjord);
        assert!(props.contains(&("--radius-m".to_string(), "12px".to_string())));
        assert!(props.contains(&("--radius-l".to_string(), "20px".to_string())));
    }

    #[test]
    fn devtools_keep_their_sheet_for_the_built_in_look_and_follow_any_other() {
        // The roles must be design tokens DevTools' sheet already sets for the variant:
        // a role that is not there would be a name DevTools do not have.
        let source = include_str!("../../ui/devtools-theme.css");
        let (light_rules, dark_rules) = source
            .split_once(":root.theme-with-dark-background")
            .unwrap();
        let (themes, _) = installed();
        for variant in Variant::ALL {
            assert_eq!(devtools_sheet(&theme::builtin::default_look(variant)), "");
            let rules = match variant {
                Variant::Light => light_rules,
                Variant::Dark => dark_rules,
            };
            for theme in &themes[1..] {
                let sheet = devtools_sheet(&theme.look(variant));
                let roles: Vec<&str> = sheet
                    .lines()
                    .filter_map(|l| l.trim().strip_prefix("--"))
                    .filter_map(|l| l.split(':').next())
                    .collect();
                assert_eq!(roles.len(), 40, "{} {variant}", theme.id);
                for role in roles {
                    assert!(rules.contains(&format!("--{role}:")), "{role} in {variant}");
                }
            }
        }
        // Fjord's dark surface is the base the dark panels use.
        let fjord = find(&themes, "builtin.fjord").unwrap().look(Variant::Dark);
        assert!(devtools_sheet(&fjord).contains("--sys-color-base: #1f2630 !important;"));
    }

    /// The value `sheet` gives the custom property `name`.
    fn token<'a>(sheet: &'a str, name: &str) -> Option<&'a str> {
        let prefix = format!("  --{name}: ");
        sheet
            .lines()
            .find_map(|l| l.strip_prefix(prefix.as_str()))
            .and_then(|v| v.strip_suffix(" !important;"))
    }

    #[test]
    fn the_pdf_viewer_takes_the_dark_looks_colours() {
        // Golden values for the built-in dark look, by hand: ground #1c1c1e and surface
        // #27272a as they are; text #ffffffeb over the surface is 235 + 0.078 * 39 =
        // 238.1 -> #eeeeee; the accent #4f7fd9 mixed 35 % towards white is 79 + 61.6,
        // 127 + 44.8, 217 + 13.3 -> #8dace6; the hover fill keeps its alpha.
        let sheet = pdf_viewer_sheet(&theme::builtin::default_look(PDF_VIEWER_VARIANT));
        assert!(sheet.starts_with(":root:root:root {\n"), "{sheet}");
        assert_eq!(
            token(&sheet, "viewer-pdf-toolbar-background-color"),
            Some("#1c1c1e")
        );
        assert_eq!(
            token(&sheet, "viewer-side-background-color"),
            Some("#1c1c1e")
        );
        assert_eq!(token(&sheet, "google-grey-900"), Some("#27272a"));
        assert_eq!(token(&sheet, "google-grey-200"), Some("#eeeeee"));
        assert_eq!(token(&sheet, "google-blue-300"), Some("#8dace6"));
        assert_eq!(
            token(&sheet, "viewer-text-annotation-active-color"),
            Some("#4f7fd9")
        );
        assert_eq!(token(&sheet, "color-sys-state-hover"), Some("#ffffff0f"));
        assert_eq!(
            token(&sheet, "cr-fallback-color-on-surface-rgb"),
            Some("238, 238, 238")
        );
        // The built-in look leaves radii to the elements.
        assert_eq!(token(&sheet, "cr-card-border-radius"), None);
    }

    #[test]
    fn the_fullscreen_hint_is_the_looks_text_on_its_surface() {
        // The built-in dark look: surface #27272a; text #ffffffeb over it is #eeeeee
        // (see the PDF viewer's golden values).
        let dark = theme::builtin::default_look(Variant::Dark);
        assert_eq!(fullscreen_hint_colours(&dark), (0xff27_272a, 0xffee_eeee));
        // Opaque in every installed theme and variant, never text on its own colour.
        let (themes, _) = installed();
        for theme in &themes {
            for variant in [Variant::Light, Variant::Dark] {
                let (background, text) = fullscreen_hint_colours(&theme.look(variant));
                assert_eq!(background & 0xff00_0000, 0xff00_0000, "{}", theme.id);
                assert_eq!(text & 0xff00_0000, 0xff00_0000, "{}", theme.id);
                assert_ne!(background, text, "{}", theme.id);
            }
        }
    }

    #[test]
    fn the_pdf_viewer_follows_every_theme_with_each_token_once() {
        let (themes, _) = installed();
        for theme in &themes {
            let look = theme.look(PDF_VIEWER_VARIANT);
            let sheet = pdf_viewer_sheet(&look);
            let names: Vec<&str> = sheet
                .lines()
                .filter_map(|l| l.trim().strip_prefix("--"))
                .filter_map(|l| l.split(':').next())
                .collect();
            let unique: std::collections::HashSet<&&str> = names.iter().collect();
            assert_eq!(unique.len(), names.len(), "{}: {sheet}", theme.id);
            assert_eq!(
                token(&sheet, "viewer-pdf-toolbar-background-color"),
                Some(look.colour(Colour::Ground).to_string().as_str()),
                "{}",
                theme.id
            );
        }
        // Fjord's dark ground and its middle radius.
        let fjord = find(&themes, "builtin.fjord")
            .unwrap()
            .look(PDF_VIEWER_VARIANT);
        let sheet = pdf_viewer_sheet(&fjord);
        assert_eq!(
            token(&sheet, "viewer-pdf-toolbar-background-color"),
            Some("#151a21")
        );
        assert_eq!(token(&sheet, "cr-card-border-radius"), Some("12px"));
    }
}
