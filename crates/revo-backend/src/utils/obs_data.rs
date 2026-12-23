//! Owning wrappers for libobs data objects, so early returns cannot leak them.

use revo_lib::obs;

pub struct ObsData(*mut obs::obs_data_t);

impl ObsData {
    pub fn new() -> Result<Self, String> {
        // SAFETY: no preconditions; null means out of memory.
        let data = unsafe { obs::obs_data_create() };
        if data.is_null() {
            return Err("failed to create obs_data".to_string());
        }
        Ok(Self(data))
    }

    /// Takes over a reference libobs returned.
    pub fn own(data: *mut obs::obs_data_t) -> Result<Self, String> {
        match data.is_null() {
            true => Err("libobs returned no data".to_string()),
            false => Ok(Self(data)),
        }
    }

    pub fn from_json(json: &str) -> Result<Self, String> {
        let json = super::cstr::lossy(json);
        // SAFETY: the text is alive for the call.
        Self::own(unsafe { obs::obs_data_create_from_json(json.as_ptr()) })
    }

    /// The settings of a source or filter as OBS saves them: typed, nested and
    /// without defaults.
    ///
    /// # Safety
    /// `source` is alive.
    pub unsafe fn saved_settings(source: *mut obs::obs_source_t) -> Result<Self, String> {
        // Some plugins put their state into the settings only when asked.
        obs::obs_source_save(source);
        Self::own(obs::obs_source_get_settings(source))
    }

    pub fn to_value(&self) -> Result<serde_json::Value, String> {
        serde_json::from_str(&self.to_json()?).map_err(|e| format!("unreadable obs data: {e}"))
    }

    pub fn as_ptr(&self) -> *mut obs::obs_data_t {
        self.0
    }

    pub fn set_string(&self, key: &std::ffi::CStr, value: &str) {
        let value = super::cstr::lossy(value);
        // SAFETY: `self` is alive and libobs copies both strings.
        unsafe { obs::obs_data_set_string(self.0, key.as_ptr(), value.as_ptr()) }
    }

    pub fn set_int(&self, key: &std::ffi::CStr, value: i64) {
        // SAFETY: as above.
        unsafe { obs::obs_data_set_int(self.0, key.as_ptr(), value) }
    }

    pub fn set_array(&self, key: &std::ffi::CStr, array: &ObsDataArray) {
        // SAFETY: both are alive; libobs takes its own reference.
        unsafe { obs::obs_data_set_array(self.0, key.as_ptr(), array.0) }
    }

    pub fn to_json(&self) -> Result<String, String> {
        // SAFETY: the string belongs to the object and is copied right away.
        unsafe {
            let json = obs::obs_data_get_json(self.0);
            if json.is_null() {
                return Err("failed to serialize obs data".to_string());
            }
            Ok(std::ffi::CStr::from_ptr(json)
                .to_string_lossy()
                .into_owned())
        }
    }
}

impl Drop for ObsData {
    fn drop(&mut self) {
        // SAFETY: this is the reference `new` obtained.
        unsafe { obs::obs_data_release(self.0) }
    }
}

pub struct ObsDataArray(*mut obs::obs_data_array_t);

impl ObsDataArray {
    pub fn new() -> Result<Self, String> {
        // SAFETY: no preconditions.
        Self::own(unsafe { obs::obs_data_array_create() })
    }

    /// Every source libobs would save.
    pub fn saved_sources() -> Result<Self, String> {
        // SAFETY: needs a running libobs, like every caller of this module.
        Self::own(unsafe { obs::obs_save_sources() })
    }

    fn own(array: *mut obs::obs_data_array_t) -> Result<Self, String> {
        if array.is_null() {
            return Err("failed to create an obs data array".to_string());
        }
        Ok(Self(array))
    }

    pub fn push(&self, item: &ObsData) {
        // SAFETY: both are alive; libobs takes its own reference.
        unsafe { obs::obs_data_array_push_back(self.0, item.0) };
    }
}

impl Drop for ObsDataArray {
    fn drop(&mut self) {
        // SAFETY: this is the reference `own` received.
        unsafe { obs::obs_data_array_release(self.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_survive_hostile_text_and_release_their_parts() {
        let doc = ObsData::new().unwrap();
        let list = ObsDataArray::new().unwrap();
        for name in ["a\0b", "zażółć"] {
            let item = ObsData::new().unwrap();
            item.set_string(c"name", name);
            list.push(&item);
        }
        doc.set_array(c"scenes", &list);
        drop(list);
        doc.set_int(c"version", 1);
        let json: serde_json::Value = serde_json::from_str(&doc.to_json().unwrap()).unwrap();
        assert_eq!(json["scenes"][0]["name"], "ab");
        assert_eq!(json["scenes"][1]["name"], "zażółć");
        assert_eq!(json["version"], 1);
    }
}
