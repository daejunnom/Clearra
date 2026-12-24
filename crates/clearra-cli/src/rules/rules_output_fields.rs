pub(crate) use clearra_app::commands::{
    builtin_kick_profile, kick_capability_fields as capability_fields,
};

use crate::output::{CliOutput, CommandRenderer, RenderFormat, SummaryRenderContract};

pub(crate) fn render_rules(
    fields: Vec<(impl Into<String>, String)>,
    format: RenderFormat,
) -> CliOutput {
    CommandRenderer::render_output(
        "rules",
        SummaryRenderContract::render_fields(fields),
        format,
    )
}
