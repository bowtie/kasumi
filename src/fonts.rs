//! The fonts that ship inside the program, so it looks the same on a PC that does not have them.
//! Inter (settings window text) and Maple Mono NF (the overlay's numbers and the widgets' preview),
//! both under the SIL Open Font License; the licences are next to the files in `assets/fonts`.

/// Maple Mono NF in the weights the widgets use: Medium, SemiBold and Bold.
pub const MAPLE_MONO: [&[u8]; 3] = [
    include_bytes!("../assets/fonts/MapleMono-NF-Medium.ttf"),
    include_bytes!("../assets/fonts/MapleMono-NF-SemiBold.ttf"),
    include_bytes!("../assets/fonts/MapleMono-NF-Bold.ttf"),
];

/// Inter, a variable font, and the family the settings window and the tray menu ask it for.
pub const INTER: &[u8] = include_bytes!("../assets/fonts/InterVariable.ttf");
pub const INTER_FAMILY: &str = "Inter Variable Text";

/// A DirectWrite font collection holding `files` (one of the fonts above), read from the program's own bytes. `None`
/// when it cannot be made (before Windows 10 1703): the caller then asks for the system font of the
/// same name, and DirectWrite falls back to another if that is missing too.
pub fn collection(
    factory: &windows::Win32::Graphics::DirectWrite::IDWriteFactory,
    files: &[&'static [u8]],
) -> Option<windows::Win32::Graphics::DirectWrite::IDWriteFontCollection> {
    use windows::core::Interface;
    use windows::Win32::Graphics::DirectWrite::{IDWriteFactory5, IDWriteFontCollection};
    unsafe {
        let factory5: IDWriteFactory5 = factory.cast().ok()?;
        let loader = factory5.CreateInMemoryFontFileLoader().ok()?;
        factory.RegisterFontFileLoader(&loader).ok()?;
        let builder = factory5.CreateFontSetBuilder().ok()?;
        for bytes in files {
            // The bytes are `'static`, so they outlive the loader without an owner object.
            let file = loader.CreateInMemoryFontFileReference(factory, bytes.as_ptr() as *const _, bytes.len() as u32, None).ok()?;
            builder.AddFontFile(&file).ok()?;
        }
        let set = builder.CreateFontSet().ok()?;
        let collection = factory5.CreateFontCollectionFromFontSet(&set).ok()?;
        collection.cast::<IDWriteFontCollection>().ok()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_bundled_maple_mono_loads_without_being_installed() {
        use windows::core::w;
        use windows::Win32::Graphics::DirectWrite::{DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED};
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
            let collection = super::collection(&factory, &super::MAPLE_MONO).expect("a collection from the bundled bytes");
            let (mut index, mut exists) = (0u32, windows::core::BOOL(0));
            collection.FindFamilyName(w!("Maple Mono NF"), &mut index, &mut exists).unwrap();
            assert!(exists.as_bool(), "the family is in the bundled collection");
            let family = collection.GetFontFamily(index).unwrap();
            assert!(family.GetFontCount() >= 3, "medium, semibold and bold");
            let inter = super::collection(&factory, &[super::INTER]).expect("a collection from the bundled bytes");
            inter.FindFamilyName(&windows::core::HSTRING::from(super::INTER_FAMILY), &mut index, &mut exists).unwrap();
            assert!(exists.as_bool(), "Inter's family is in its collection");
        }
    }
}
