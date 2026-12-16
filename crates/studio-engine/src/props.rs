//! 소스·필터의 설정 항목을 화면이 그릴 수 있는 모양으로 바꾼다.
//!
//! OBS 플러그인은 설정 항목(이름, 종류, 고를 수 있는 값)을 스스로 알려 준다.
//! 그대로 읽어 넘기므로 플러그인마다 설정 화면을 따로 만들 필요가 없다.

use std::ffi::c_void;

use anyhow::{anyhow, bail};
use serde::Serialize;
use serde_json::Value;

use crate::raw::{cs, obs, st, Data, Source};

#[derive(Serialize, Default)]
pub struct Prop {
    pub name: String,
    pub label: String,
    /// bool, int, float, text, path, list, color, button, font, editable_list, group, info, unknown
    pub kind: &'static str,
    pub enabled: bool,
    pub visible: bool,
    pub value: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub slider: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub suffix: String,
    /// text: default, password, multiline / path: file, save, directory
    #[serde(skip_serializing_if = "no_mode")]
    pub mode: &'static str,
    /// path: OBS 형식의 파일 종류 거르개
    #[serde(skip_serializing_if = "String::is_empty")]
    pub filter: String,
    /// list: 직접 입력도 되는 목록
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub editable: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<Choice>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub alpha: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Prop>,
}

fn no_mode(mode: &&'static str) -> bool {
    mode.is_empty()
}

#[derive(Serialize)]
pub struct Choice {
    pub label: String,
    pub value: Value,
    pub disabled: bool,
}

#[derive(Serialize)]
pub struct PropsDto {
    pub uuid: String,
    pub name: String,
    pub kind: String,
    pub props: Vec<Prop>,
}

/// 소스의 설정 항목과 지금 값을 읽는다.
pub fn describe(source: &Source) -> PropsDto {
    let settings = source.settings();
    let values = settings.value_with_defaults();
    let props = unsafe {
        let props = obs::obs_source_properties(source.ptr());
        if props.is_null() {
            Vec::new()
        } else {
            // 값에 따라 보이고 숨는 항목을 지금 값 기준으로 맞춘다.
            obs::obs_properties_apply_settings(props, settings.as_ptr());
            let list = walk(props, &values);
            obs::obs_properties_destroy(props);
            list
        }
    };
    PropsDto {
        uuid: source.uuid(),
        name: source.name(),
        kind: source.kind(),
        props,
    }
}

/// 바뀐 값만 담은 `patch` 를 소스에 적용한다.
pub fn apply(source: &Source, patch: &Value) -> anyhow::Result<()> {
    if !patch.is_object() {
        bail!("설정 값의 모양이 잘못되었습니다.");
    }
    let data = Data::from_value(patch).ok_or_else(|| anyhow!("설정 값을 읽지 못했습니다."))?;
    source.update(&data);
    Ok(())
}

/// 설정 화면의 단추(예: "새로 고침")를 누른다.
pub fn click(source: &Source, name: &str) -> anyhow::Result<()> {
    unsafe {
        let props = obs::obs_source_properties(source.ptr());
        if props.is_null() {
            bail!("이 소스에는 설정 항목이 없습니다.");
        }
        let prop = obs::obs_properties_get(props, cs(name).as_ptr());
        let found = !prop.is_null();
        if found {
            obs::obs_property_button_clicked(prop, source.ptr() as *mut c_void);
        }
        obs::obs_properties_destroy(props);
        if !found {
            bail!("단추를 찾지 못했습니다.");
        }
    }
    Ok(())
}

/// 목록 항목 `name` 에서 고를 수 있는 첫 값. 기본값이 비어 있는 장치 목록을 채울 때 쓴다.
pub fn first_choice(source: &Source, name: &str, skip: &[&str]) -> Option<String> {
    unsafe {
        let props = obs::obs_source_properties(source.ptr());
        if props.is_null() {
            return None;
        }
        let prop = obs::obs_properties_get(props, cs(name).as_ptr());
        let mut found = None;
        if !prop.is_null() {
            for idx in 0..obs::obs_property_list_item_count(prop) {
                if obs::obs_property_list_item_disabled(prop, idx) {
                    continue;
                }
                let value = st(obs::obs_property_list_item_string(prop, idx));
                if !value.is_empty() && !skip.contains(&value.as_str()) {
                    found = Some(value);
                    break;
                }
            }
        }
        obs::obs_properties_destroy(props);
        found
    }
}

unsafe fn walk(props: *mut obs::obs_properties_t, values: &Value) -> Vec<Prop> {
    let mut out = Vec::new();
    let mut p = obs::obs_properties_first(props);
    while !p.is_null() {
        out.push(one(p, values));
        if !obs::obs_property_next(&mut p) {
            break;
        }
    }
    out
}

unsafe fn one(p: *mut obs::obs_property_t, values: &Value) -> Prop {
    let name = st(obs::obs_property_name(p));
    let stored = values.get(&name).cloned();
    let mut prop = Prop {
        label: st(obs::obs_property_description(p)),
        enabled: obs::obs_property_enabled(p),
        visible: obs::obs_property_visible(p),
        kind: "unknown",
        ..Prop::default()
    };
    match obs::obs_property_get_type(p) {
        obs::obs_property_type_OBS_PROPERTY_BOOL => {
            prop.kind = "bool";
            prop.value = stored.unwrap_or(Value::Bool(false));
        }
        obs::obs_property_type_OBS_PROPERTY_INT => {
            prop.kind = "int";
            prop.value = stored.unwrap_or_else(|| Value::from(0));
            prop.min = Some(obs::obs_property_int_min(p) as f64);
            prop.max = Some(obs::obs_property_int_max(p) as f64);
            prop.step = Some((obs::obs_property_int_step(p) as f64).max(1.0));
            prop.slider =
                obs::obs_property_int_type(p) == obs::obs_number_type_OBS_NUMBER_SLIDER;
            prop.suffix = st(obs::obs_property_int_suffix(p));
        }
        obs::obs_property_type_OBS_PROPERTY_FLOAT => {
            prop.kind = "float";
            prop.value = stored.unwrap_or_else(|| Value::from(0.0));
            prop.min = Some(obs::obs_property_float_min(p));
            prop.max = Some(obs::obs_property_float_max(p));
            let step = obs::obs_property_float_step(p);
            prop.step = Some(if step > 0.0 { step } else { 0.01 });
            prop.slider =
                obs::obs_property_float_type(p) == obs::obs_number_type_OBS_NUMBER_SLIDER;
            prop.suffix = st(obs::obs_property_float_suffix(p));
        }
        obs::obs_property_type_OBS_PROPERTY_TEXT => {
            prop.value = stored.unwrap_or_else(|| Value::from(""));
            match obs::obs_property_text_type(p) {
                obs::obs_text_type_OBS_TEXT_INFO => prop.kind = "info",
                kind => {
                    prop.kind = "text";
                    prop.mode = match kind {
                        obs::obs_text_type_OBS_TEXT_PASSWORD => "password",
                        obs::obs_text_type_OBS_TEXT_MULTILINE => "multiline",
                        _ => "default",
                    };
                }
            }
        }
        obs::obs_property_type_OBS_PROPERTY_PATH => {
            prop.kind = "path";
            prop.value = stored.unwrap_or_else(|| Value::from(""));
            prop.mode = match obs::obs_property_path_type(p) {
                obs::obs_path_type_OBS_PATH_FILE_SAVE => "save",
                obs::obs_path_type_OBS_PATH_DIRECTORY => "directory",
                _ => "file",
            };
            prop.filter = st(obs::obs_property_path_filter(p));
        }
        obs::obs_property_type_OBS_PROPERTY_LIST => {
            prop.kind = "list";
            prop.editable =
                obs::obs_property_list_type(p) == obs::obs_combo_type_OBS_COMBO_TYPE_EDITABLE;
            let format = obs::obs_property_list_format(p);
            for idx in 0..obs::obs_property_list_item_count(p) {
                let value = match format {
                    obs::obs_combo_format_OBS_COMBO_FORMAT_INT => {
                        Value::from(obs::obs_property_list_item_int(p, idx))
                    }
                    obs::obs_combo_format_OBS_COMBO_FORMAT_FLOAT => {
                        Value::from(obs::obs_property_list_item_float(p, idx))
                    }
                    obs::obs_combo_format_OBS_COMBO_FORMAT_BOOL => {
                        Value::from(obs::obs_property_list_item_bool(p, idx))
                    }
                    _ => Value::from(st(obs::obs_property_list_item_string(p, idx))),
                };
                prop.options.push(Choice {
                    label: st(obs::obs_property_list_item_name(p, idx)),
                    value,
                    disabled: obs::obs_property_list_item_disabled(p, idx),
                });
            }
            prop.value = stored.unwrap_or_else(|| match format {
                obs::obs_combo_format_OBS_COMBO_FORMAT_INT => Value::from(0),
                obs::obs_combo_format_OBS_COMBO_FORMAT_FLOAT => Value::from(0.0),
                obs::obs_combo_format_OBS_COMBO_FORMAT_BOOL => Value::from(false),
                _ => Value::from(""),
            });
        }
        kind @ (obs::obs_property_type_OBS_PROPERTY_COLOR
        | obs::obs_property_type_OBS_PROPERTY_COLOR_ALPHA) => {
            prop.kind = "color";
            prop.alpha = kind == obs::obs_property_type_OBS_PROPERTY_COLOR_ALPHA;
            prop.value = stored.unwrap_or_else(|| Value::from(0xFFFF_FFFFu32));
        }
        obs::obs_property_type_OBS_PROPERTY_BUTTON => prop.kind = "button",
        obs::obs_property_type_OBS_PROPERTY_FONT => {
            prop.kind = "font";
            prop.value = stored.unwrap_or(Value::Null);
        }
        obs::obs_property_type_OBS_PROPERTY_EDITABLE_LIST => {
            prop.kind = "editable_list";
            prop.value = stored.unwrap_or_else(|| Value::Array(Vec::new()));
            prop.filter = st(obs::obs_property_editable_list_filter(p));
        }
        obs::obs_property_type_OBS_PROPERTY_GROUP => {
            prop.kind = "group";
            let content = obs::obs_property_group_content(p);
            if !content.is_null() {
                prop.children = walk(content, values);
            }
            // 켜고 끄는 묶음이면 값이 있고, 아니면 없다.
            prop.value = stored.unwrap_or(Value::Null);
        }
        _ => {}
    }
    prop.name = name;
    prop
}
