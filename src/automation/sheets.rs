//! Sheet actions shared by native sessions, standalone CLI and MCP.
use super::*;

pub fn run(controller: &mut Controller, command: Command) -> ActionResult<Value> {
    let result = match command {
        Command::ListSheets(_) => {
            return Ok(json!({"sheets":controller.sheets(),
                "active_sheet_id":controller.active_sheet_id(),
                "can_recover_deleted_sheet":controller.can_recover_deleted_sheet()}));
        }
        Command::AddSheet(_) => controller.add_sheet(),
        Command::RecoverDeletedSheet(_) => controller.recover_deleted_sheet(),
        Command::SwitchSheet(args) => controller.switch_sheet(args.sheet_id),
        Command::DuplicateSheet(args) => controller.duplicate_sheet(args.sheet_id),
        Command::RenameSheet(args) => controller.rename_sheet(args.sheet_id, &args.name),
        Command::MoveSheet(args) => controller.move_sheet(args.sheet_id, args.destination_index),
        Command::DeleteSheet(args) => {
            controller.delete_sheet(args.sheet_id, args.confirm_populated)
        }
        other => {
            return Err(ActionError::new(
                "unknown_action",
                format!("Not a sheet action: {}", other.name()),
            ));
        }
    }?;
    Ok(
        json!({"changed":result.changed,"active_sheet_id":result.active_sheet_id,
        "sheets":controller.sheets(),"can_recover_deleted_sheet":controller.can_recover_deleted_sheet()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_actions_mutate_one_design_and_export_only_active_sheet() {
        let mut c = Controller::new();
        c.add_rectangle(1., 1., 10., 10.).unwrap();
        let added = run_action(&mut c, "add_sheet", json!({})).unwrap();
        let id = added["active_sheet_id"].as_u64().unwrap();
        assert_eq!(added["sheets"].as_array().unwrap().len(), 2);
        let document = run_action(&mut c, "document", json!({})).unwrap();
        assert_eq!(document["requires_project_file"], true);
        assert_eq!(document["document"]["shapes"], json!([]));
        run_action(&mut c, "rename_sheet", json!({"sheet_id":id,"name":"Lid"})).unwrap();
        run_action(&mut c, "switch_sheet", json!({"sheet_id":1})).unwrap();
        assert_eq!(c.document().shapes.len(), 1);
        let before = c.metadata_for_comparison().unwrap();
        assert!(run_action(&mut c, "delete_sheet", json!({"sheet_id":1})).is_err());
        assert_eq!(c.metadata_for_comparison().unwrap(), before);
        assert!(run_action(&mut c, "add_sheet", json!({"surprise":true})).is_err());
        run_action(
            &mut c,
            "delete_sheet",
            json!({"sheet_id":1,"confirm_populated":true}),
        )
        .unwrap();
        run_action(&mut c, "recover_deleted_sheet", json!({})).unwrap();
        assert_eq!(c.document().shapes.len(), 1);
    }
}
