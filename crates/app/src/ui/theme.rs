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
use theme::{Colour, Font, Look, Other, Refusal, Rgba, Theme, Token, Tokens, Value, Variant};

/// The interface's main colour as the appearance settings name it: one of the accent
/// swatches (`theme::builtin::ACCENTS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Accent {
    #[default]
    Blue,
    Green,
    Purple,
    Orange,
    Pink,
    Graphite,
}

impl Accent {
    const ALL: [Accent; 6] = [
        Accent::Blue,
        Accent::Green,
        Accent::Purple,
        Accent::Orange,
        Accent::Pink,
        Accent::Graphite,
    ];

    /// The swatch's colours. The names are the same as the swatches', which a test
    /// checks, so the lookup cannot miss.
    fn swatch(self) -> Option<theme::builtin::Accent> {
        let name = match self {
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

/// How round the interface's corners are, as the appearance settings name it.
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

/// The user's overrides of the chosen theme, per variant: the top layer of the look.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Overrides {
    pub dark: Tokens,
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

    /// Sets `token` in both variants, or removes it with `None`. A colour takes the
    /// same value in both; the accent swatches give their own per variant through
    /// [`Overrides::with_appearance`].
    fn set_both(&mut self, token: Token, value: Option<Value>) -> Result<(), String> {
        for variant in Variant::ALL {
            match &value {
                Some(value) => self.get_mut(variant).set(token, value.clone())?,
                None => self.get_mut(variant).remove(token),
            }
        }
        Ok(())
    }

    /// The appearance controls' view of the overrides: the accent swatch, density,
    /// corners and glass they show as chosen. Overrides that match no control show as
    /// the control's default.
    pub fn appearance(&self) -> (Accent, Density, Corners, bool) {
        let dark = &self.dark;
        let accent = match dark.get(Token::Colour(Colour::Accent)) {
            Some(Value::Colour(c)) => Accent::ALL
                .into_iter()
                .find(|a| a.swatch().is_some_and(|s| s.dark == *c))
                .unwrap_or_default(),
            _ => Accent::default(),
        };
        let density = match dark.get(Token::Other(Other::Density)) {
            Some(Value::Density(theme::Density::Compact)) => Density::Compact,
            Some(Value::Density(theme::Density::Spacious)) => Density::Spacious,
            _ => Density::Normal,
        };
        let radii = RADII.map(|r| match dark.get(Token::Other(r)) {
            Some(Value::Number(n)) => Some(*n),
            _ => None,
        });
        let corners = if radii == SQUARE {
            Corners::Square
        } else if radii == ROUND {
            Corners::Round
        } else {
            Corners::Normal
        };
        let glass = !matches!(dark.get(Token::Other(Other::GlassBlur)), Some(Value::Number(n)) if *n == 0.0);
        (accent, density, corners, glass)
    }

    /// These overrides with the appearance controls' choices: a default choice removes
    /// its override, so the theme's own value shows.
    pub fn with_appearance(
        mut self,
        accent: Accent,
        density: Density,
        corners: Corners,
        glass: bool,
    ) -> Result<Overrides, String> {
        let accent_token = Token::Colour(Colour::Accent);
        match accent.swatch() {
            Some(swatch) if accent != Accent::default() => {
                for variant in Variant::ALL {
                    self.get_mut(variant)
                        .set(accent_token, Value::Colour(swatch.colour(variant)))?;
                }
            }
            _ => self.set_both(accent_token, None)?,
        }
        let density = match density {
            Density::Compact => Some(Value::Density(theme::Density::Compact)),
            Density::Normal => None,
            Density::Spacious => Some(Value::Density(theme::Density::Spacious)),
        };
        self.set_both(Token::Other(Other::Density), density)?;
        let radii = match corners {
            Corners::Square => SQUARE,
            Corners::Normal => [None; 3],
            Corners::Round => ROUND,
        };
        for (other, radius) in RADII.into_iter().zip(radii) {
            self.set_both(Token::Other(other), radius.map(Value::Number))?;
        }
        // No blur turns the glass off: floating surfaces are opaque.
        let blur = (!glass).then_some(Value::Number(0.0));
        self.set_both(Token::Other(Other::GlassBlur), blur)?;
        Ok(self)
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
                    "accent" => serde_json::from_value(value.clone())
                        .map(|a| accent = a)
                        .is_ok(),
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

/// Checks `overrides` over the theme `id` in both variants: the first rule broken, or
/// `Ok`. A theme that is not installed is checked as the default one.
pub fn check(themes: &[Theme], id: &str, overrides: &Overrides) -> Result<(), Refusal> {
    for variant in Variant::ALL {
        let base = match find(themes, id) {
            Some(theme) => theme.look(variant),
            None => theme::builtin::default_look(variant),
        };
        theme::rules::check(&base.with(overrides.get(variant)))?;
    }
    Ok(())
}

/// The id of the theme the browser starts with.
pub fn default_id() -> String {
    DEFAULT_ID.to_string()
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

/// The custom property a colour token sets. The accent is `--ui-accent` because
/// several style rules use a local `--accent` for their own tone (`sitecard.css`).
fn colour_property(colour: Colour) -> String {
    match colour {
        Colour::Accent => "--ui-accent".to_string(),
        other => format!("--{}", other.name()),
    }
}

/// `look` as custom properties for the UI page's documents, `[name, value]`: every
/// colour, the radii the look sets, the glass, the shadows' strength, the spring and
/// the font. Every value is written here from a typed value.
pub fn properties(look: &Look) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Colour::ALL
        .into_iter()
        .map(|c| (colour_property(c), look.colour(c).to_string()))
        .collect();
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

    #[test]
    fn every_accent_has_a_swatch() {
        for accent in Accent::ALL {
            assert!(accent.swatch().is_some(), "{accent:?}");
        }
        assert_eq!(Accent::ALL.len(), ACCENTS.len());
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
            "light": {"accent": "#cf7a26", "radius-s": 4.0, "radius-m": 4.0, "radius-l": 6.0, "density": "spacious", "glass-blur": 0.0},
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
        for accent in Accent::ALL {
            for density in [Density::Compact, Density::Normal, Density::Spacious] {
                for corners in [Corners::Square, Corners::Normal, Corners::Round] {
                    for glass in [true, false] {
                        let overrides = Overrides::default()
                            .with_appearance(accent, density, corners, glass)
                            .unwrap();
                        assert_eq!(overrides.appearance(), (accent, density, corners, glass));
                    }
                }
            }
        }
        // Today's defaults are no overrides at all.
        let defaults = Overrides::default()
            .with_appearance(Accent::Blue, Density::Normal, Corners::Normal, true)
            .unwrap();
        assert_eq!(defaults, Overrides::default());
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
        assert_eq!(get("--accent"), None);
        assert_eq!(get("--tint-purple"), Some("#8a63c9"));
        assert_eq!(get("--radius-m"), None);
        assert_eq!(get("--glass-blur"), Some("18px"));
        assert_eq!(get("--glass-opacity"), Some("0.72"));
        assert_eq!(get("--shadow-strength"), Some("1"));
        assert_eq!(get("--spring"), Some("cubic-bezier(0.22, 1.18, 0.36, 1)"));
        assert_eq!(
            get("--font"),
            Some("\"Inter Variable\", system-ui, sans-serif")
        );
        // Every colour token has a property.
        assert_eq!(
            props.iter().filter(|(_, v)| v.starts_with('#')).count(),
            Colour::ALL.len()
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
}
