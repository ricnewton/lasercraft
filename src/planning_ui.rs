//! Pending keys for one selected outline. Shared document metadata owns accepted keys.
#[derive(Clone, Debug)]
pub struct PlanningDraft {
    pub document_id: String,
    pub revision: u64,
    pub shape_id: u64,
    pub values: [String; 2],
    original: [String; 2],
}

pub fn accept_key_draft(text: &str) -> bool {
    text.len() <= 32
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'-' | b'+' | b'.'))
}

impl PlanningDraft {
    pub fn new(
        document_id: String,
        revision: u64,
        shape_id: u64,
        keys: Option<(i32, i32)>,
    ) -> Self {
        let values = keys.map_or_else(
            || [String::new(), String::new()],
            |(layer, priority)| [layer.to_string(), priority.to_string()],
        );
        Self {
            document_id,
            revision,
            shape_id,
            original: values.clone(),
            values,
        }
    }
    pub fn matches(&self, document_id: &str, revision: u64, shape_id: u64) -> bool {
        self.document_id == document_id && self.revision == revision && self.shape_id == shape_id
    }
    pub fn replace(&mut self, field: usize, text: &str) -> bool {
        if !accept_key_draft(text) || self.values[field] == text {
            return false;
        }
        self.values[field] = text.into();
        true
    }
    pub fn pending(&self) -> bool {
        self.values != self.original
    }
    pub fn keys(&self) -> Result<(i32, i32), String> {
        let parse = |field: usize| {
            self.values[field].parse::<i32>().map_err(|_| "Enter explicit whole Layer and Priority values from -2147483648 to 2147483647; blank is unassigned".to_string())
        };
        Ok((parse(0)?, parse(1)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_signed_keys_and_unassigned_are_distinct() {
        let mut draft = PlanningDraft::new("doc".into(), 3, 7, None);
        assert!(!draft.pending());
        assert!(draft.keys().is_err());
        draft.replace(0, "-2147483648");
        draft.replace(1, "2147483647");
        assert_eq!(draft.keys().unwrap(), (i32::MIN, i32::MAX));
        assert!(draft.pending());
        assert!(draft.matches("doc", 3, 7));
        assert!(!draft.matches("doc", 4, 7));
        assert!(!draft.matches("doc", 3, 8));
        for value in ["", "-", "0.5", "2147483648", "-2147483649"] {
            draft.replace(0, value);
            assert!(draft.keys().is_err(), "{value}");
        }
        draft.replace(0, "0");
        draft.replace(1, "0");
        assert_eq!(draft.keys().unwrap(), (0, 0));
        assert!(!draft.replace(0, &"9".repeat(33)));
        assert!(!accept_key_draft("1\n2"));
    }
}
