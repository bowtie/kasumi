//! The themes besides Kasumi's own, as shadcn.io lists them (https://www.shadcn.io/theme): each one is
//! a base colour (the shadcn palette it sits on: Neutral, Zinc, Mauve, Taupe, Olive, Mist or Stone)
//! and a primary colour, with the name shadcn.io gives it. The values are its dark mode, in OKLCH
//! as written there. Presets that look alike (the same base and a primary of the same hue) are
//! left out, one of each kept.
//! With Kasumi's own the count stays a multiple of
//! four, so the picker's last row is full.

/// An OKLCH colour: lightness, chroma, hue in degrees.
pub type Oklch = (f32, f32, f32);

/// The surfaces and text of a theme.
pub struct Base {
    pub background: Oklch,
    pub foreground: Oklch,
    pub card: Oklch,
    pub muted: Oklch,
    pub muted_foreground: Oklch,
}

const MAUVE: Base = Base { background: (0.145, 0.008, 326.0), foreground: (0.985, 0.0, 0.0), card: (0.212, 0.019, 322.12), muted: (0.263, 0.024, 320.12), muted_foreground: (0.711, 0.019, 323.02) };
const TAUPE: Base = Base { background: (0.147, 0.004, 49.3), foreground: (0.986, 0.002, 67.8), card: (0.214, 0.009, 43.1), muted: (0.268, 0.011, 36.5), muted_foreground: (0.714, 0.014, 41.2) };
const ZINC: Base = Base { background: (0.141, 0.005, 285.823), foreground: (0.985, 0.0, 0.0), card: (0.21, 0.006, 285.885), muted: (0.274, 0.006, 286.033), muted_foreground: (0.705, 0.015, 286.067) };
const NEUTRAL: Base = Base { background: (0.145, 0.0, 0.0), foreground: (0.985, 0.0, 0.0), card: (0.205, 0.0, 0.0), muted: (0.269, 0.0, 0.0), muted_foreground: (0.708, 0.0, 0.0) };
const OLIVE: Base = Base { background: (0.153, 0.006, 107.1), foreground: (0.988, 0.003, 106.5), card: (0.228, 0.013, 107.4), muted: (0.286, 0.016, 107.4), muted_foreground: (0.737, 0.021, 106.9) };
const MIST: Base = Base { background: (0.148, 0.004, 228.8), foreground: (0.987, 0.002, 197.1), card: (0.218, 0.008, 223.9), muted: (0.275, 0.011, 216.9), muted_foreground: (0.723, 0.014, 214.4) };
const STONE: Base = Base { background: (0.147, 0.004, 49.25), foreground: (0.985, 0.001, 106.423), card: (0.216, 0.006, 56.043), muted: (0.268, 0.007, 34.298), muted_foreground: (0.709, 0.01, 56.259) };

// The primaries, as shadcn's dark mode has them.
const PURPLE: Oklch = (0.438, 0.218, 303.724);
const INDIGO: Oklch = (0.398, 0.195, 277.366);
const PINK: Oklch = (0.459, 0.187, 3.815);
const VIOLET: Oklch = (0.432, 0.232, 292.759);
const FUCHSIA: Oklch = (0.452, 0.211, 324.591);
const ORANGE: Oklch = (0.47, 0.157, 37.304);
const RED: Oklch = (0.444, 0.177, 26.899);
const ROSE: Oklch = (0.455, 0.188, 13.697);
const AMBER: Oklch = (0.473, 0.137, 46.201);
const YELLOW: Oklch = (0.795, 0.184, 86.047);
const SKY: Oklch = (0.443, 0.11, 240.79);
const GREEN: Oklch = (0.448, 0.119, 151.328);
const LIME: Oklch = (0.768, 0.233, 130.85);
const TEAL: Oklch = (0.437, 0.078, 188.216);
const WHITE: Oklch = (0.922, 0.0, 0.0);

pub const THEMES: &[(&str, &str, &Base, Oklch)] = &[
    ("art-deco", "Art Deco", &TAUPE, YELLOW),
    ("caffeine", "Caffeine", &TAUPE, WHITE),
    ("catppuccin", "Catppuccin", &MAUVE, PURPLE),
    ("claude", "Claude", &TAUPE, ORANGE),
    ("cosmic-night", "Cosmic Night", &MAUVE, VIOLET),
    ("cyberpunk", "Cyberpunk", &MAUVE, FUCHSIA),
    ("dark-matter", "Dark Matter", &MIST, AMBER),
    ("doom-64", "Doom 64", &TAUPE, RED),
    ("ghibli-studio", "Studio Ghibli", &OLIVE, LIME),
    ("material-design", "Material Design", &MAUVE, INDIGO),
    ("nature", "Nature", &OLIVE, GREEN),
    ("northern-lights", "Northern Lights", &MIST, GREEN),
    ("perpetuity", "Perpetuity", &MIST, TEAL),
    ("retro-arcade", "Retro Arcade", &MIST, PINK),
    ("slack", "Slack", &ZINC, FUCHSIA),
    ("soft-pop", "Soft Pop", &MIST, INDIGO),
    ("spotify", "Spotify", &NEUTRAL, GREEN),
    ("tangerine", "Tangerine", &STONE, ORANGE),
    ("twitter", "Twitter", &ZINC, SKY),
    ("valorant", "Valorant", &TAUPE, ROSE),
    ("vercel", "Vercel", &NEUTRAL, WHITE),
    ("vintage-paper", "Vintage Paper", &OLIVE, AMBER),
    ("violet-bloom", "Violet Bloom", &ZINC, VIOLET),
];
