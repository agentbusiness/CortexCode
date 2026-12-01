//! Content credentials (C2PA, `c2pa` crate) on every picture this plugin makes or changes
//! (decision D9.1): a manifest whose actions say the picture was created by a generative model
//! (IPTC `trainedAlgorithmicMedia`; `compositeWithTrainedAlgorithmicMedia` for a change of an
//! existing picture), naming the model.
//!
//! The signature is made with an ephemeral certificate made for this process (`EphemeralSigner`):
//! the manifest is readable and binds to the file's bytes, but it is not signed by a certificate
//! a C2PA trust list knows, so a validator reports the signer as untrusted. No key is kept, so no
//! secret is stored. When signing fails the picture is kept unsigned and the failure is logged.

use c2pa::{Builder, BuilderIntent, Context, DigitalSourceType, EphemeralSigner};
use serde_json::json;
use std::io::Cursor;
use std::path::Path;

/// Write the credentials into the PNG at `path`. True when they were written.
pub fn sign(path: &Path, model: &str, changed: bool) -> bool {
    match try_sign(path, model, changed) {
        Ok(()) => true,
        Err(why) => {
            tracing::warn!("image: the content credentials of {} were not written: {why}", path.display());
            false
        }
    }
}

fn try_sign(path: &Path, model: &str, changed: bool) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    // The certificate is the process's own, so the check right after signing would only report
    // that no trust list knows it.
    let context = Context::new().with_settings(r#"{"verify": {"verify_after_sign": false}}"#).map_err(|error| error.to_string())?;
    let title = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "picture.png".to_owned());
    let definition = json!({
        "title": title,
        "claim_generator_info": [{ "name": "CortexCode", "version": env!("CARGO_PKG_VERSION") }],
    });
    let mut builder = Builder::from_context(context).with_definition(definition).map_err(|error| error.to_string())?;
    let source = if changed { DigitalSourceType::CompositeWithTrainedAlgorithmicMedia } else { DigitalSourceType::TrainedAlgorithmicMedia };
    builder.set_intent(BuilderIntent::Create(source.clone()));
    let source_uri = serde_json::to_value(&source).map_err(|error| error.to_string())?;
    builder
        .add_action(json!({
            "action": "c2pa.created",
            "digitalSourceType": source_uri,
            "softwareAgent": { "name": model },
            "description": "created by a generative model",
        }))
        .map_err(|error| error.to_string())?;
    let signer = EphemeralSigner::new("cortexcode.local").map_err(|error| error.to_string())?;
    let mut input = Cursor::new(bytes);
    let mut output = Cursor::new(Vec::new());
    builder.sign(&signer, "image/png", &mut input, &mut output).map_err(|error| error.to_string())?;
    let partial = path.with_extension("png.c2pa");
    std::fs::write(&partial, output.into_inner()).map_err(|error| error.to_string())?;
    std::fs::rename(&partial, path).map_err(|error| error.to_string())
}
