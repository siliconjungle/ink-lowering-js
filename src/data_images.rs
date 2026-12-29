//! Emit checked finite data images as ordinary, separately owned ES modules.
//! This consumer never discovers recipes or chooses a size/performance policy.
use super::{Emission, MetadataEncoding, lower_with_metadata, lower_with_layout, quote};
use ink_core::{core::CheckedModule, data_images::CheckedImages, LangResult};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub struct DataEmission {
    pub program: Emission,
    /// Runtime bundle assembly must write every file beside the main module.
    pub providers: Vec<(String, Emission)>,
}

pub fn lower_with_data_images(module: &CheckedModule, images: &CheckedImages) -> LangResult<DataEmission> {
    lower_data_images_with_metadata(module, images, MetadataEncoding::Literal)
}

pub fn lower_data_images_with_metadata(
    module: &CheckedModule,
    images: &CheckedImages,
    encoding: MetadataEncoding,
) -> LangResult<DataEmission> {
    let nodes = images.sites(module)?;
    let mut fingerprint = Sha256::new();
    if encoding == MetadataEncoding::Parsed {
        fingerprint.update(b"ink-data-images-parsed-metadata-v1\0");
    }
    fingerprint.update(module.bytes()?);
    for image in images.images() {
        let bytes = image.generator().bytes()?;
        fingerprint.update((bytes.len() as u64).to_le_bytes());
        fingerprint.update(bytes);
        fingerprint.update((image.entry().len() as u64).to_le_bytes());
        fingerprint.update(image.entry().as_bytes());
    }
    // Filenames are deployment identities only; the sealed check above is the
    // admission boundary. No host object or exported metadata supplies a value.
    let namespace = format!("{:x}", fingerprint.finalize());
    let mut providers = vec![];
    let mut calls = vec![];
    let mut imports = String::new();
    let mut bytes = 0usize;
    let mut shared = BTreeMap::new();
    for image in images.images() {
        let key = (image.generator().bytes()?, image.entry().to_owned());
        if let Some(index) = shared.get(&key) {
            calls.push(format!("__inkDataImage{index}[{}]()", quote(image.entry())));
            continue;
        }
        let index = providers.len();
        shared.insert(key, index);
        let emission = lower_with_metadata(image.generator(), encoding)?;
        bytes = bytes.checked_add(emission.javascript.len()).ok_or("data image emitted byte budget")?;
        if bytes > 4_000_000 { return Err("data image emitted byte budget".into()); }
        let name = format!("ink-data-image-{namespace}-{index}.mjs");
        imports.push_str(&format!("import {{functions as __inkDataImage{index}}} from {};\n", quote(&format!("./{name}"))));
        calls.push(format!("__inkDataImage{index}[{}]()", quote(image.entry())));
        providers.push((name, emission));
    }
    let sites = nodes.into_iter().map(|(node, index)| (node, calls[index].clone())).collect::<BTreeMap<_, _>>();
    let mut program = lower_with_layout(module, None, &BTreeSet::new(), &[], &[], None, &[], &sites, super::Exports::module(encoding))?;
    program.javascript = imports + &program.javascript;
    program.manifest["javascript_sha256"] = serde_json::json!(format!("{:x}", Sha256::digest(program.javascript.as_bytes())));
    Ok(DataEmission { program, providers })
}
