//! Native calls into the game's managed methods by RVA; everything after `init` runs on the main thread.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use crate::engine::versions::Methods;

type P = *mut c_void;
type M = *const c_void;
type Get = unsafe extern "C-unwind" fn(P, M) -> P;
type GetI32 = unsafe extern "C-unwind" fn(P, M) -> i32;
type GetBool = unsafe extern "C-unwind" fn(P, M) -> u8;
type Act = unsafe extern "C-unwind" fn(P, M);
type SetI32 = unsafe extern "C-unwind" fn(P, i32, M);
type SetBool = unsafe extern "C-unwind" fn(P, bool, M);
type SetObj = unsafe extern "C-unwind" fn(P, P, M);
type GetWithObj = unsafe extern "C-unwind" fn(P, P, M) -> P;

// Nothing here catches a managed throw, so every call checks what would make it throw first.
const NO_METHOD: M = null();
const STRING_LENGTH: usize = 0x10;
const STRING_CHARS: usize = 0x14;
const LIST_ITEMS: u32 = 0x10;
const LIST_SIZE: u32 = 0x18;
const LIST_VERSION: u32 = 0x1C;
const ARRAY_LENGTH: u32 = 0x18;
const ARRAY_ITEMS: u32 = 0x20;

struct Api {
    base: usize,
    methods: Methods,
}

static API: OnceLock<Api> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Obj(pub *mut c_void);

// Only touched on the main thread; Send lets the menu keep objects in a static Mutex.
unsafe impl Send for Obj {}

impl Default for Obj {
    fn default() -> Self {
        Self(null_mut())
    }
}

impl Obj {
    pub fn is_null(self) -> bool {
        self.0.is_null()
    }
}

/// Stores the image base and method RVAs; later calls are no-ops.
pub fn init(base: usize, methods: Methods) {
    let _ = API.set(Api { base, methods });
}

/// The method at `pick`'s RVA, typed as `F`.
fn method<F: Copy>(pick: fn(&Methods) -> u32) -> Result<F, String> {
    let api = API.get().ok_or("il2cpp not initialised")?;
    let address = api.base + pick(&api.methods) as usize;
    assert_eq!(size_of::<F>(), size_of::<usize>());
    Ok(unsafe { std::mem::transmute_copy(&address) })
}

/// UnityEngine.Object's bool conversion: false once destroyed.
pub fn alive(o: Obj) -> bool {
    if o.is_null() {
        return false;
    }
    let Ok(implicit) = method::<unsafe extern "C-unwind" fn(P, M) -> u8>(|m| m.object_op_implicit) else { return false };
    unsafe { implicit(o.0, NO_METHOD) != 0 }
}

/// Unity's natives throw on a destroyed object.
fn live(o: Obj, what: &str) -> Result<P, String> {
    if alive(o) { Ok(o.0) } else { Err(format!("{what}: null or destroyed object")) }
}

fn some(o: Obj, what: &str) -> Result<P, String> {
    if o.is_null() { Err(format!("{what}: null object")) } else { Ok(o.0) }
}

fn get(this: P, pick: fn(&Methods) -> u32) -> Result<Obj, String> {
    let f: Get = method(pick)?;
    Ok(Obj(unsafe { f(this, NO_METHOD) }))
}

fn get_i32(this: P, pick: fn(&Methods) -> u32) -> Result<i32, String> {
    let f: GetI32 = method(pick)?;
    Ok(unsafe { f(this, NO_METHOD) })
}

fn get_bool(this: P, pick: fn(&Methods) -> u32) -> Result<bool, String> {
    let f: GetBool = method(pick)?;
    Ok(unsafe { f(this, NO_METHOD) } != 0)
}

fn act(this: P, pick: fn(&Methods) -> u32) -> Result<(), String> {
    let f: Act = method(pick)?;
    unsafe { f(this, NO_METHOD) };
    Ok(())
}

fn set_i32(this: P, pick: fn(&Methods) -> u32, value: i32) -> Result<(), String> {
    let f: SetI32 = method(pick)?;
    unsafe { f(this, value, NO_METHOD) };
    Ok(())
}

fn set_bool(this: P, pick: fn(&Methods) -> u32, value: bool) -> Result<(), String> {
    let f: SetBool = method(pick)?;
    unsafe { f(this, value, NO_METHOD) };
    Ok(())
}

fn set_obj(this: P, pick: fn(&Methods) -> u32, value: Obj) -> Result<(), String> {
    let f: SetObj = method(pick)?;
    unsafe { f(this, value.0, NO_METHOD) };
    Ok(())
}

fn set_string(this: P, pick: fn(&Methods) -> u32, value: &str) -> Result<(), String> {
    set_obj(this, pick, string(value)?)
}

pub fn string(s: &str) -> Result<Obj, String> {
    let utf16: Vec<u16> = s.encode_utf16().collect();
    let length = i32::try_from(utf16.len()).map_err(|e| e.to_string())?;
    let allocate: unsafe extern "C-unwind" fn(i32, M) -> P = method(|m| m.string_fast_allocate)?;
    let o = Obj(unsafe { allocate(length, NO_METHOD) });
    if o.is_null() {
        return Err("FastAllocateString returned null".into());
    }
    unsafe { std::ptr::copy_nonoverlapping(utf16.as_ptr(), (o.0 as usize + STRING_CHARS) as *mut u16, utf16.len()) };
    Ok(o)
}

pub fn read_string(o: Obj) -> String {
    if o.is_null() {
        return String::new();
    }
    unsafe {
        let length = *((o.0 as usize + STRING_LENGTH) as *const i32);
        let chars = std::slice::from_raw_parts((o.0 as usize + STRING_CHARS) as *const u16, length.max(0) as usize);
        String::from_utf16_lossy(chars)
    }
}

/// Reads a field at a byte offset; a null object reads as the default.
pub unsafe fn field<T: Copy + Default>(o: Obj, off: u32) -> T {
    if o.is_null() { T::default() } else { unsafe { *((o.0 as usize + off as usize) as *const T) } }
}

/// Writes a field at a byte offset; a null object is left alone.
pub unsafe fn set_field<T>(o: Obj, off: u32, v: T) {
    if !o.is_null() {
        unsafe { *((o.0 as usize + off as usize) as *mut T) = v };
    }
}

pub fn array_items(array: Obj) -> Vec<Obj> {
    let length: u32 = unsafe { field(array, ARRAY_LENGTH) };
    (0..length).map(|i| unsafe { field(array, ARRAY_ITEMS + i * 8) }).collect()
}

pub fn list_items(list: Obj) -> Vec<Obj> {
    let items: Obj = unsafe { field(list, LIST_ITEMS) };
    let size: i32 = unsafe { field(list, LIST_SIZE) };
    (0..size.max(0) as u32).map(|i| unsafe { field(items, ARRAY_ITEMS + i * 8) }).collect()
}

// List<T> by hand: Genshin's shared generic code reads its rgctx through the MethodInfo we can't pass.
fn list_parts(list: Obj, what: &str) -> Result<(Obj, usize, usize), String> {
    some(list, what)?;
    let items: Obj = unsafe { field(list, LIST_ITEMS) };
    some(items, what)?;
    let size: i32 = unsafe { field(list, LIST_SIZE) };
    let capacity: u32 = unsafe { field(items, ARRAY_LENGTH) };
    Ok((items, size.max(0) as usize, capacity as usize))
}

fn list_touch(list: Obj, size: usize) {
    unsafe {
        set_field(list, LIST_SIZE, size as i32);
        set_field(list, LIST_VERSION, field::<i32>(list, LIST_VERSION).wrapping_add(1));
    }
}

pub fn list_clear(list: Obj) -> Result<(), String> {
    let (items, size, _) = list_parts(list, "List.Clear")?;
    for i in 0..size {
        unsafe { set_field(items, ARRAY_ITEMS + i as u32 * 8, null_mut::<c_void>()) };
    }
    list_touch(list, 0);
    Ok(())
}

/// Adds without growing: callers clear the list or `list_reserve` first.
pub fn list_push(list: Obj, item: Obj) -> Result<(), String> {
    let (items, size, capacity) = list_parts(list, "List.Add")?;
    if size >= capacity {
        return Err("List.Add: no capacity left".into());
    }
    unsafe { set_field(items, ARRAY_ITEMS + size as u32 * 8, item.0) };
    list_touch(list, size + 1);
    Ok(())
}

pub fn list_remove_at(list: Obj, index: usize) -> Result<(), String> {
    let (items, size, _) = list_parts(list, "List.RemoveAt")?;
    if index >= size {
        return Err(format!("List.RemoveAt: index {index} past {size}"));
    }
    unsafe {
        for i in index..size - 1 {
            let next: P = field(items, ARRAY_ITEMS + (i as u32 + 1) * 8);
            set_field(items, ARRAY_ITEMS + i as u32 * 8, next);
        }
        set_field(items, ARRAY_ITEMS + (size as u32 - 1) * 8, null_mut::<c_void>());
    }
    list_touch(list, size - 1);
    Ok(())
}

/// Grows into a fresh `element_type[]` if `extra` won't fit; the type must be the list's own T.
pub fn list_reserve(list: Obj, element_type: Obj, extra: usize) -> Result<(), String> {
    let (items, size, capacity) = list_parts(list, "List.Capacity")?;
    let total = size + extra;
    if total > capacity {
        some(element_type, "Array.CreateInstance")?;
        let length = i32::try_from(total.max(capacity * 2)).map_err(|e| e.to_string())?;
        let create: unsafe extern "C-unwind" fn(P, i32, M) -> P = method(|m| m.array_create_instance)?;
        let grown = Obj(unsafe { create(element_type.0, length, NO_METHOD) });
        some(grown, "Array.CreateInstance")?;
        for i in 0..size as u32 {
            unsafe { set_field(grown, ARRAY_ITEMS + i * 8, field::<P>(items, ARRAY_ITEMS + i * 8)) };
        }
        unsafe { set_field(list, LIST_ITEMS, grown.0) };
    }
    Ok(())
}

pub fn get_type(o: Obj) -> Result<Obj, String> {
    get(some(o, "GetType")?, |m| m.object_get_type)
}

/// A fresh Dropdown.OptionData of `option_type` carrying `text`.
pub fn new_option(option_type: Obj, text: &str) -> Result<Obj, String> {
    let create: unsafe extern "C-unwind" fn(P, M) -> P = method(|m| m.activator_create_instance)?;
    let option = Obj(unsafe { create(some(option_type, "Activator.CreateInstance")?, NO_METHOD) });
    set_string(some(option, "Activator.CreateInstance")?, |m| m.option_data_set_text, text)?;
    Ok(option)
}

pub fn option_text(option: Obj) -> Result<String, String> {
    get(some(option, "OptionData.get_text")?, |m| m.option_data_get_text).map(read_string)
}

pub fn name(o: Obj) -> Result<String, String> {
    get(live(o, "get_name")?, |m| m.object_get_name).map(read_string)
}

pub fn set_name(o: Obj, value: &str) -> Result<(), String> {
    set_string(live(o, "set_name")?, |m| m.object_set_name, value)
}

pub fn destroy(o: Obj) -> Result<(), String> {
    let destroy: unsafe extern "C-unwind" fn(P, M) = method(|m| m.object_destroy)?;
    unsafe { destroy(live(o, "Destroy")?, NO_METHOD) };
    Ok(())
}

pub fn instantiate(original: Obj, parent: Obj) -> Result<Obj, String> {
    let instantiate: unsafe extern "C-unwind" fn(P, P, M) -> P = method(|m| m.object_instantiate)?;
    Ok(Obj(unsafe { instantiate(live(original, "Instantiate")?, live(parent, "Instantiate parent")?, NO_METHOD) }))
}

pub fn game_object(component: Obj) -> Result<Obj, String> {
    get(live(component, "get_gameObject")?, |m| m.component_get_game_object)
}

pub fn transform(component: Obj) -> Result<Obj, String> {
    get(live(component, "get_transform")?, |m| m.component_get_transform)
}

pub fn component(o: Obj, ty: Obj) -> Result<Obj, String> {
    let f: GetWithObj = method(|m| m.component_get_component)?;
    Ok(Obj(unsafe { f(live(o, "GetComponent")?, some(ty, "GetComponent type")?, NO_METHOD) }))
}

/// A Component[]; read it with `array_items`.
pub fn components_in_children(o: Obj, ty: Obj, include_inactive: bool) -> Result<Obj, String> {
    let f: unsafe extern "C-unwind" fn(P, P, bool, M) -> P = method(|m| m.component_get_components_in_children)?;
    Ok(Obj(unsafe { f(live(o, "GetComponentsInChildren")?, some(ty, "GetComponentsInChildren type")?, include_inactive, NO_METHOD) }))
}

pub fn active_self(game_object: Obj) -> Result<bool, String> {
    get_bool(live(game_object, "get_activeSelf")?, |m| m.game_object_get_active_self)
}

pub fn active_in_hierarchy(game_object: Obj) -> Result<bool, String> {
    get_bool(live(game_object, "get_activeInHierarchy")?, |m| m.game_object_get_active_in_hierarchy)
}

pub fn set_active(game_object: Obj, value: bool) -> Result<(), String> {
    set_bool(live(game_object, "SetActive")?, |m| m.game_object_set_active, value)
}

pub fn parent(transform: Obj) -> Result<Obj, String> {
    get(live(transform, "get_parent")?, |m| m.transform_get_parent)
}

pub fn child_count(transform: Obj) -> Result<i32, String> {
    get_i32(live(transform, "get_childCount")?, |m| m.transform_get_child_count)
}

pub fn child(transform: Obj, index: i32) -> Result<Obj, String> {
    // Out of range throws.
    if !(0..child_count(transform)?).contains(&index) {
        return Err(format!("GetChild: no child {index}"));
    }
    let f: unsafe extern "C-unwind" fn(P, i32, M) -> P = method(|m| m.transform_get_child)?;
    Ok(Obj(unsafe { f(transform.0, index, NO_METHOD) }))
}

pub fn sibling_index(transform: Obj) -> Result<i32, String> {
    get_i32(live(transform, "GetSiblingIndex")?, |m| m.transform_get_sibling_index)
}

pub fn set_sibling_index(transform: Obj, index: i32) -> Result<(), String> {
    set_i32(live(transform, "SetSiblingIndex")?, |m| m.transform_set_sibling_index, index)
}

pub fn set_as_last_sibling(transform: Obj) -> Result<(), String> {
    act(live(transform, "SetAsLastSibling")?, |m| m.transform_set_as_last_sibling)
}

pub fn find(transform: Obj, name: &str) -> Result<Obj, String> {
    let f: GetWithObj = method(|m| m.transform_find)?;
    Ok(Obj(unsafe { f(live(transform, "Find")?, string(name)?.0, NO_METHOD) }))
}

pub fn interactable(selectable: Obj) -> Result<bool, String> {
    get_bool(live(selectable, "get_interactable")?, |m| m.selectable_get_interactable)
}

pub fn set_interactable(selectable: Obj, value: bool) -> Result<(), String> {
    set_bool(live(selectable, "set_interactable")?, |m| m.selectable_set_interactable, value)
}

pub fn pointer_down(selectable: Obj) -> Result<bool, String> {
    get_bool(live(selectable, "get_isPointerDown")?, |m| m.selectable_get_is_pointer_down)
}

pub fn pointer_inside(selectable: Obj) -> Result<bool, String> {
    get_bool(live(selectable, "get_isPointerInside")?, |m| m.selectable_get_is_pointer_inside)
}

pub fn text(text: Obj) -> Result<String, String> {
    get(live(text, "get_text")?, |m| m.text_get_text).map(read_string)
}

pub fn set_text(text: Obj, value: &str) -> Result<(), String> {
    set_string(live(text, "set_text")?, |m| m.text_set_text, value)
}

pub fn value(dropdown: Obj) -> Result<i32, String> {
    get_i32(live(dropdown, "get_value")?, |m| m.dropdown_get_value)
}

pub fn set_value(dropdown: Obj, value: i32) -> Result<(), String> {
    set_i32(live(dropdown, "set_value")?, |m| m.dropdown_set_value, value)
}

pub fn refresh_shown_value(dropdown: Obj) -> Result<(), String> {
    act(live(dropdown, "RefreshShownValue")?, |m| m.dropdown_refresh_shown_value)
}

/// The dropdown's List<OptionData>.
pub fn options(dropdown: Obj) -> Result<Obj, String> {
    get(live(dropdown, "get_options")?, |m| m.dropdown_get_options)
}

pub fn clear_options(dropdown: Obj) -> Result<(), String> {
    act(live(dropdown, "ClearOptions")?, |m| m.dropdown_clear_options)
}

pub fn caption_text(dropdown: Obj) -> Result<Obj, String> {
    get(live(dropdown, "get_captionText")?, |m| m.dropdown_get_caption_text)
}

pub fn remove_all_listeners(dropdown: Obj) -> Result<(), String> {
    let event = get(live(dropdown, "get_onValueChanged")?, |m| m.dropdown_get_on_value_changed)?;
    act(some(event, "RemoveAllListeners")?, |m| m.unity_event_remove_all_listeners)
}

/// MonoDropdownExtention's own.
pub fn has_dropdown_list(dropdown: Obj) -> Result<bool, String> {
    get_bool(live(dropdown, "HasDropdownList")?, |m| m.dropdown_extension_has_dropdown_list)
}

/// MonoDropdownExtention's own.
pub fn hide(dropdown: Obj) -> Result<(), String> {
    act(live(dropdown, "Hide")?, |m| m.dropdown_extension_hide)
}

pub fn update_select(tabs: Obj, index: i32) -> Result<(), String> {
    set_i32(live(tabs, "UpdateSelect")?, |m| m.tab_group_update_select, index)
}

pub fn add_other_setting_group(page: Obj) -> Result<Obj, String> {
    get(live(page, "AddOtherSettingGroup")?, |m| m.setting_page_add_other_group)
}

pub fn remove_item(list: Obj, item: Obj) -> Result<(), String> {
    let f: unsafe extern "C-unwind" fn(P, P, M) -> u8 = method(|m| m.reusable_list_remove)?;
    unsafe { f(live(list, "Remove")?, some(item, "Remove item")?, NO_METHOD) };
    Ok(())
}

pub fn set_group_title(group: Obj, title: &str) -> Result<(), String> {
    set_string(live(group, "set_title")?, |m| m.setting_group_set_title, title)
}

pub fn clear_group(group: Obj) -> Result<(), String> {
    act(live(group, "ClearAll")?, |m| m.setting_group_clear_all)
}

pub fn add_dropdown_setting(group: Obj) -> Result<Obj, String> {
    let f: unsafe extern "C-unwind" fn(P, bool, bool, M) -> P = method(|m| m.setting_group_add_dropdown)?;
    Ok(Obj(unsafe { f(live(group, "AddDropdownSetting")?, false, false, NO_METHOD) }))
}

/// MonoDropdownSetting's dropdown; its only override is in the UGC editor's rows.
pub fn dropdown(setting: Obj) -> Result<Obj, String> {
    get(live(setting, "get_dropdown")?, |m| m.dropdown_setting_get_dropdown)
}

pub fn set_setting_active(setting: Obj, value: bool) -> Result<(), String> {
    set_bool(live(setting, "SetSettingActive")?, |m| m.setting_item_set_active, value)
}

pub fn set_description(setting: Obj, value: &str) -> Result<(), String> {
    set_string(live(setting, "set_description")?, |m| m.dropdown_setting_set_description, value)
}

/// The graphics setting's dropdown labels (List<string>), null for a type the game has none for.
pub fn graphic_setting_labels(kind: i32) -> Result<Obj, String> {
    let f: unsafe extern "C-unwind" fn(i32, M) -> P = method(|m| m.graphic_setting_labels)?;
    Ok(Obj(unsafe { f(kind, NO_METHOD) }))
}
