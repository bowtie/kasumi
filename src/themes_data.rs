//! The palettes of the themes besides Tokyo Night. Each has its own surfaces, text, accent and figure colours, all of one
//! family, layered as Tokyo Night's are.

/// A theme's colours.
pub struct Palette {
    /// The config's name for it, and the one shown.
    pub id: &'static str,
    pub name: &'static str,
    /// From the back to the front: the wells, the window and the overlay, a closed card, an open one, and lines.
    pub surfaces: [u32; 5],
    /// From the numbers to the quietest hint.
    pub text: [u32; 4],
    pub accent: u32,
    /// Blue, teal, green, yellow, orange, red, magenta and cyan, for the figures.
    pub figures: [u32; 8],
}

pub const THEMES: &[Palette] = &[
    // Black lacquer, brass and enamel.
    Palette {
        id: "art-deco",
        name: "Art Deco",
        surfaces: [0x0c0b09, 0x15130f, 0x1d1a14, 0x262219, 0x4d4229],
        text: [0xf2e8cf, 0xd4c9a8, 0xa39a7d, 0x8c8469],
        accent: 0xd9b65a,
        figures: [0x71a0e5, 0x4fc39c, 0x9dc861, 0xf1c961, 0xee904d, 0xe5586c, 0xbd84d6, 0x76d1e3],
    },
    // Mocha, as published (catppuccin.com/palette): base for the window, surface0 and 1 on it, and mauve, its own default
    // accent.
    Palette {
        id: "catppuccin",
        name: "Catppuccin",
        surfaces: [0x181825, 0x1e1e2e, 0x26263a, 0x313244, 0x45475a],
        text: [0xcdd6f4, 0xbac2de, 0x9399b2, 0x7f849c],
        accent: 0xcba6f7,
        figures: [0x89b4fa, 0x94e2d5, 0xa6e3a1, 0xf9e2af, 0xfab387, 0xf38ba8, 0xcba6f7, 0x89dceb],
    },
    // Claude's dark window and its clay, with the quiet blues and greens of its paper look.
    Palette {
        id: "claude",
        name: "Claude",
        surfaces: [0x1f1e1c, 0x262624, 0x2f2e2b, 0x383733, 0x4d4b45],
        text: [0xf0eee6, 0xc3c0b6, 0xa09d92, 0x8a877d],
        accent: 0xd97757,
        figures: [0x70a9e4, 0x67c9b1, 0xa3c666, 0xedc15a, 0xf19f51, 0xea5c64, 0xb895e2, 0x88d5e8],
    },
    // Neon on a violet night.
    Palette {
        id: "cyberpunk",
        name: "Cyberpunk",
        surfaces: [0x0b0b1a, 0x12122a, 0x17173a, 0x1e1e3f, 0x37376e],
        text: [0xeceff4, 0xc3c8e6, 0x9095bd, 0x787da8],
        accent: 0xff4fd8,
        figures: [0x5c9dff, 0x00f0c8, 0x7dff8a, 0xffe94d, 0xff9f45, 0xff5470, 0xc77dff, 0x3de8ff],
    },
    // Embers and cold steel on near black.
    Palette {
        id: "dark-matter",
        name: "Dark Matter",
        surfaces: [0x0d0c0e, 0x141315, 0x1a191b, 0x211f22, 0x37343a],
        text: [0xd6d3d1, 0xb8b4b1, 0x928d8b, 0x7d7876],
        accent: 0xe78a53,
        figures: [0x76a1d9, 0x62b9b2, 0x99c070, 0xecc573, 0xec9152, 0xe25e64, 0xbf87c7, 0x99d3dc],
    },
    // As published (stephango.com/flexoki): its dark side, with the 300 colours for the figures, so they
    // read over a game.
    Palette {
        id: "flexoki",
        name: "Flexoki",
        surfaces: [0x100f0f, 0x1c1b1a, 0x232221, 0x282726, 0x403e3c],
        text: [0xcecdc3, 0xb7b5ac, 0x9f9d96, 0x878580],
        accent: 0x3aa99f,
        figures: [0x66a0c8, 0x5abdac, 0xa0af54, 0xdfb431, 0xec8b49, 0xe8705f, 0xe47da8, 0x87d3c3],
    },
    // As published (morhetz/gruvbox): its dark backgrounds in order, and the bright colours. The cyan is between
    // its blue and its aqua.
    Palette {
        id: "gruvbox",
        name: "Gruvbox",
        surfaces: [0x1d2021, 0x282828, 0x32302f, 0x3c3836, 0x504945],
        text: [0xebdbb2, 0xd5c4a1, 0xa89984, 0x928374],
        accent: 0xfe8019,
        figures: [0x83a598, 0x8ec07c, 0xb8bb26, 0xfabd2f, 0xfe8019, 0xfb4934, 0xd3869b, 0x89b38a],
    },
    // The Wave, as published (rebelot/kanagawa.nvim): sumi ink, fuji white and carp yellow.
    Palette {
        id: "kanagawa",
        name: "Kanagawa",
        surfaces: [0x16161d, 0x1f1f28, 0x252530, 0x2a2a37, 0x454559],
        text: [0xdcd7ba, 0xc8c093, 0x938aa9, 0x7f7a8c],
        accent: 0xe6c384,
        figures: [0x7e9cd8, 0x7aa89f, 0x98bb6c, 0xe6c384, 0xffa066, 0xe46876, 0x957fb8, 0x7fb4ca],
    },
    // Material 3's dark surfaces and its violet, with Material's 300 colours.
    Palette {
        id: "material-design",
        name: "Material Design",
        surfaces: [0x0f0d13, 0x141218, 0x1d1b20, 0x2b2930, 0x49454f],
        text: [0xe6e0e9, 0xcac4d0, 0xa39ea9, 0x938f99],
        accent: 0xd0bcff,
        figures: [0x64b5f6, 0x4db6ac, 0x81c784, 0xffd54f, 0xff8a65, 0xe57373, 0xba68c8, 0x4dd0e1],
    },
    // The floor of a forest.
    Palette {
        id: "nature",
        name: "Nature",
        surfaces: [0x141f17, 0x1b281e, 0x213025, 0x283a2c, 0x3f5643],
        text: [0xf0ebe0, 0xd3cfbd, 0xa3ac98, 0x8b9682],
        accent: 0x81c784,
        figures: [0x63b1e2, 0x5fcbac, 0xa5d363, 0xeec651, 0xee9748, 0xea6b5e, 0xd190d4, 0x8ddde9],
    },
    // As published (nordtheme.com): polar night, snow storm, frost and aurora. The window, the wells and the quiet
    // texts are made from those (nord0 is the cards), and the red is lighter, to be read as text.
    Palette {
        id: "nord",
        name: "Nord",
        surfaces: [0x20242d, 0x262b35, 0x2e3440, 0x3b4252, 0x4c566a],
        text: [0xeceff4, 0xd8dee9, 0xaeb7c7, 0x98a2b5],
        accent: 0x88c0d0,
        figures: [0x81a1c1, 0x8fbcbb, 0xa3be8c, 0xebcb8b, 0xd08770, 0xd97589, 0xb48ead, 0x88c0d0],
    },
    // Aurora over a polar night.
    Palette {
        id: "northern-lights",
        name: "Northern Lights",
        surfaces: [0x0e1524, 0x131c2e, 0x182338, 0x1d2a42, 0x34466a],
        text: [0xdfe9f5, 0xb9c7db, 0x8a9ab8, 0x7686a4],
        accent: 0x5fe0a2,
        figures: [0x6fa8ff, 0x48d6c4, 0x7ee787, 0xf2d675, 0xffa775, 0xff7a90, 0xb794ff, 0x6fe3f5],
    },
    // A teal terminal.
    Palette {
        id: "perpetuity",
        name: "Perpetuity",
        surfaces: [0x08151a, 0x0c1f26, 0x102830, 0x15313a, 0x285560],
        text: [0xc9f4f1, 0x9fd4d3, 0x6fa9ab, 0x5f9699],
        accent: 0x4ddada,
        figures: [0x62b0ff, 0x3fd6b6, 0x86e08a, 0xf0d56b, 0xffa764, 0xff6f6f, 0xc39bff, 0x4de8e8],
    },
    // Solarized's dark side, its colours lit up like a cabinet's.
    Palette {
        id: "retro-arcade",
        name: "Retro Arcade",
        surfaces: [0x00232c, 0x002b36, 0x04313d, 0x073642, 0x2a5a66],
        text: [0xeee8d5, 0xb9c2bd, 0x93a1a1, 0x7d9094],
        accent: 0xf0559f,
        figures: [0x4ba3e3, 0x35bfb0, 0xa9b92a, 0xe0b02c, 0xee8040, 0xf4546a, 0xb48ff2, 0x5fd0d6],
    },
    // As published (rosepinetheme.com), with rose for the accent. Pine and the orange are the Moon variant's, as its own
    // pine is too dark to read here; the green is the leaf of its Neovim theme, with
    // more colour: as published it looks grey, and a switch that is on looks off.
    Palette {
        id: "rose-pine",
        name: "Rosé Pine",
        surfaces: [0x191724, 0x1f1d2e, 0x26233a, 0x2e2a46, 0x4a4663],
        text: [0xe0def4, 0xb8b5d0, 0x908caa, 0x7f7b98],
        accent: 0xebbcba,
        figures: [0x3e8fb0, 0x9ccfd8, 0x92d094, 0xf6c177, 0xea9a97, 0xeb6f92, 0xc4a7e7, 0x76b5cb],
    },
    // Aubergine, with the four colours of the logo, lighter where they are too deep to read.
    Palette {
        id: "slack",
        name: "Slack",
        surfaces: [0x1c0f1e, 0x251428, 0x2e1932, 0x371f3b, 0x5c3a61],
        text: [0xf4ecf5, 0xd6c4d8, 0xab93af, 0x977f9b],
        accent: 0x36c5f0,
        figures: [0x5eaeff, 0x45c9c4, 0x5fd28f, 0xecb22e, 0xf58f4c, 0xf2557f, 0xd49bff, 0x5dd3f5],
    },
    // Bright pastels on ink.
    Palette {
        id: "soft-pop",
        name: "Soft Pop",
        surfaces: [0x0b0d12, 0x11141b, 0x171c25, 0x1d2430, 0x3a4558],
        text: [0xf8fafc, 0xcbd5e1, 0x94a3b8, 0x7f8ea5],
        accent: 0x8f99ff,
        figures: [0x7cb5ff, 0x2dd4bf, 0x6ee79a, 0xfcd34d, 0xffab6b, 0xf87171, 0xf472b6, 0x67e1f5],
    },
    // Dusk over a green hill.
    Palette {
        id: "ghibli-studio",
        name: "Studio Ghibli",
        surfaces: [0x18212b, 0x1e2933, 0x243140, 0x2a3846, 0x435466],
        text: [0xf3ebd6, 0xd3cfbe, 0xa5aaa5, 0x8c9493],
        accent: 0xb9cf6c,
        figures: [0x6bb1ef, 0x72d6c1, 0x9cd56a, 0xf9d46b, 0xf7a059, 0xf5727b, 0xc89bea, 0x95e2f5],
    },
    // Its Dim mode, and the colours of its buttons.
    Palette {
        id: "twitter",
        name: "Twitter",
        surfaces: [0x101a24, 0x15202b, 0x1a2733, 0x22303c, 0x3a4b5a],
        text: [0xf7f9f9, 0xc7d0d8, 0x8b98a5, 0x7a8894],
        accent: 0x1d9bf0,
        figures: [0x56b2f5, 0x3cc6c9, 0x4ccb84, 0xffd54a, 0xff9040, 0xf7566c, 0xa48bff, 0x71d3f7],
    },
    // Its navy, red and off-white.
    Palette {
        id: "valorant",
        name: "Valorant",
        surfaces: [0x0b141c, 0x0f1923, 0x14212d, 0x1a2a38, 0x36485a],
        text: [0xece8e1, 0xc9c6c2, 0x929ca3, 0x7f8a92],
        accent: 0xff4655,
        figures: [0x6aa9e0, 0x4fc9b4, 0x94cf83, 0xecc867, 0xf59a5e, 0xff4655, 0xb58ee6, 0x7fd6e8],
    },
    // Geist's dark colours, as vercel.com/geist/colors has them: grey for the window, the 900s for the figures. It has one
    // amber and one blue: the yellow and the cyan are those with some of their lightest shade.
    Palette {
        id: "vercel",
        name: "Vercel",
        surfaces: [0x000000, 0x0a0a0a, 0x121212, 0x1a1a1a, 0x2e2e2e],
        text: [0xededed, 0xc7c7c7, 0xa1a1a1, 0x878787],
        accent: 0xededed,
        figures: [0x52a8ff, 0x0ac7b4, 0x62c073, 0xffc964, 0xff990a, 0xff6166, 0xbf7af0, 0x8ac4ff],
    },
    // Sepia, and inks that have faded.
    Palette {
        id: "vintage-paper",
        name: "Vintage Paper",
        surfaces: [0x241e19, 0x2d2621, 0x342c26, 0x3a322c, 0x5a4c40],
        text: [0xece5d8, 0xd0c5b2, 0xa89c8a, 0x94877a],
        accent: 0xd0ab80,
        figures: [0x70a4d0, 0x72c0a8, 0xa5bd67, 0xe8c365, 0xe49753, 0xdd6b5e, 0xc38cbe, 0x9ad2de],
    },
    // Violet on graphite.
    Palette {
        id: "violet-bloom",
        name: "Violet Bloom",
        surfaces: [0x15131f, 0x1b1928, 0x232033, 0x2b2740, 0x48426a],
        text: [0xf0f0f5, 0xc9c8d8, 0x9897ad, 0x858499],
        accent: 0x9d78ff,
        figures: [0x6ea4ff, 0x4fd1bd, 0x6fdd93, 0xf5cf6c, 0xffa36e, 0xf98080, 0xd68cf5, 0x7ed4f7],
    },
];
