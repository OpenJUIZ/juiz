use std::fmt::Display;

use serde::{Deserialize, Serialize};

use super::{ContainerManifest, Description, ProcessManifest};

#[derive(Debug, Serialize, Deserialize)]
pub struct ComponentManifest {
    pub type_name: String,
    pub description: Description,
    pub language: String,
    pub containers: Vec<ContainerManifest>,
    pub processes: Vec<ProcessManifest>,
}

impl Display for ComponentManifest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_fmt(format_args!(
            "ComponentManifest(\"{}\", \"{}\", {}, containers=[",
            self.type_name, self.language, self.description
        ))?;
        for c in self.containers.iter() {
            f.write_fmt(format_args!("{},", c))?;
        }
        f.write_str("], processes=[")?;
        for p in self.processes.iter() {
            f.write_fmt(format_args!("{}, ", p))?;
        }

        f.write_str("])")?;
        Ok(())
    }
}

impl ComponentManifest {
    pub fn new(type_name: &str) -> Self {
        Self {
            type_name: type_name.to_owned(),
            description: Description::new(""),
            language: "rust".to_owned(),
            containers: Vec::new(),
            processes: Vec::new(),
        }
    }

    pub fn language(mut self, language: &str) -> Self {
        self.language = language.to_owned();
        self
    }

    pub fn description(mut self, description: &str) -> Self {
        self.description = description.into();
        self
    }

    pub fn add_container(mut self, container: ContainerManifest) -> Self {
        self.containers.push(container);
        self
    }

    pub fn add_process(mut self, process: ProcessManifest) -> Self {
        if let Some(container_type) = process.container_type.as_ref() {
            let m = self
                .containers
                .into_iter()
                .map(|c| {
                    if c.type_name == container_type.as_str() {
                        c.add_process(process.clone())
                    } else {
                        c
                    }
                })
                .collect::<Vec<ContainerManifest>>();
            self.containers = m;
            self
        } else {
            self.processes.push(process);
            self
        }
    }
}
