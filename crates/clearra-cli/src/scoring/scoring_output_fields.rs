pub(crate) use clearra_app::commands::scoring_app_command::profile_fields;

use crate::output::{CliOutput, CommandRenderer, RenderFormat, SummaryRenderContract};

pub(crate) fn render_scoring(
    fields: Vec<(impl Into<String>, String)>,
    format: RenderFormat,
) -> CliOutput {
    CommandRenderer::render_output(
        "scoring",
        SummaryRenderContract::render_fields(fields),
        format,
    )
}
