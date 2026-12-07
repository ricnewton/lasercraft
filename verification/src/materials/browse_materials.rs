//! Read-only public online catalogue probe; does not touch application storage.
fn main() -> Result<(), String> {
    let page =
        lasercraft::material_download::fetch_page("Birch", Some("Wood"), Some("PLYWOOD"), 0, 20)?;
    println!(
        "Online Birch plywood: {} results, {} categories",
        page["total"],
        page["categories"].as_array().map_or(0, Vec::len)
    );
    let catalogue = lasercraft::material_download::fetch_material(1137)?;
    println!(
        "Selected detail: {} record, {} recipes, complete catalogue: {}",
        catalogue.materials.len(),
        catalogue.provenance.recipe_count,
        catalogue.provenance.complete_for_query
    );
    Ok(())
}
