use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn inspect_pdf(source: &[u8]) -> Result<String, JsValue> {
    let report = structua_inspector::diagnostic_json(source).map_err(|e| JsValue::from_str(&e))?;
    serde_json::to_string(&report).map_err(|e| JsValue::from_str(&e.to_string()))
}
