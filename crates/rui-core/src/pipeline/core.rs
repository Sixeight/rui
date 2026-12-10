use anyhow::Result;

use super::model::PipelineContext;

pub trait Stage<I, O> {
    fn run(&self, input: I, ctx: &PipelineContext) -> Result<O>;
}

pub fn run_stage_sequence<T>(
    mut value: T,
    stages: &[Box<dyn Stage<T, T>>],
    ctx: &PipelineContext,
) -> Result<T> {
    for stage in stages {
        value = stage.run(value, ctx)?;
    }
    Ok(value)
}
