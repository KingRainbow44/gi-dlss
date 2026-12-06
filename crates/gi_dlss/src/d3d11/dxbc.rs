//! Minimal DXBC reader: the container hash, RDEF reflection and the pixel output count.

#[derive(Clone, Debug, Default)]
pub struct Reflection {
    pub hash: [u8; 16],
    pub constant_buffers: Vec<ConstantBuffer>,
    pub bindings: Vec<Binding>,
    pub render_target_outputs: u32,
}

#[derive(Clone, Debug)]
pub struct ConstantBuffer {
    pub name: String,
    pub size: u32,
    pub variables: Vec<Variable>,
}

#[derive(Clone, Debug)]
pub struct Variable {
    pub name: String,
    pub offset: u32,
    pub size: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingKind {
    ConstantBuffer,
    Texture,
    Sampler,
    Uav,
    Other(u32),
}

#[derive(Clone, Debug)]
pub struct Binding {
    pub name: String,
    pub kind: BindingKind,
    pub slot: u32,
    pub count: u32,
}

impl Reflection {
    pub fn hash_hex(&self) -> String {
        self.hash.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn find_binding(&self, kind: BindingKind, name: &str) -> Option<u32> {
        self.bindings.iter().find(|b| b.kind == kind && b.name == name).map(|b| b.slot)
    }

    pub fn find_variable(&self, name: &str) -> Option<(u32, &ConstantBuffer, &Variable)> {
        for buffer in &self.constant_buffers {
            if let Some(variable) = buffer.variables.iter().find(|v| v.name == name) {
                let slot = self.find_binding(BindingKind::ConstantBuffer, &buffer.name)?;
                return Some((slot, buffer, variable));
            }
        }
        None
    }

    pub fn mentions(&self, name: &str) -> bool {
        self.bindings.iter().any(|b| b.name == name)
            || self.constant_buffers.iter().any(|c| c.name == name || c.variables.iter().any(|v| v.name == name))
    }
}

pub fn parse(bytecode: &[u8]) -> Option<Reflection> {
    if bytecode.len() < 32 || &bytecode[0..4] != b"DXBC" {
        return None;
    }
    let mut reflection = Reflection::default();
    reflection.hash.copy_from_slice(&bytecode[4..20]);
    let chunk_count = read_u32(bytecode, 28)? as usize;
    for index in 0..chunk_count {
        let chunk_offset = read_u32(bytecode, 32 + index * 4)? as usize;
        let fourcc = bytecode.get(chunk_offset..chunk_offset + 4)?;
        let size = read_u32(bytecode, chunk_offset + 4)? as usize;
        let data = bytecode.get(chunk_offset + 8..chunk_offset + 8 + size)?;
        match fourcc {
            b"RDEF" => parse_rdef(data, &mut reflection)?,
            b"OSGN" => reflection.render_target_outputs = count_targets(data, 24),
            b"OSG5" | b"OSG1" => reflection.render_target_outputs = count_targets(data, 28),
            _ => {}
        }
    }
    Some(reflection)
}

fn parse_rdef(data: &[u8], reflection: &mut Reflection) -> Option<()> {
    let buffer_count = read_u32(data, 0)? as usize;
    let buffer_offset = read_u32(data, 4)? as usize;
    let binding_count = read_u32(data, 8)? as usize;
    let binding_offset = read_u32(data, 12)? as usize;
    let major = *data.get(17)?;
    let variable_stride = if major >= 5 { 40 } else { 24 };

    for index in 0..binding_count {
        let at = binding_offset + index * 32;
        let kind = match read_u32(data, at + 4)? {
            0 => BindingKind::ConstantBuffer,
            2 => BindingKind::Texture,
            3 => BindingKind::Sampler,
            4 | 6 | 8 | 9 | 10 | 11 => BindingKind::Uav,
            other => BindingKind::Other(other),
        };
        reflection.bindings.push(Binding {
            name: read_string(data, read_u32(data, at)? as usize)?,
            kind,
            slot: read_u32(data, at + 20)?,
            count: read_u32(data, at + 24)?,
        });
    }

    for index in 0..buffer_count {
        let at = buffer_offset + index * 24;
        let variable_count = read_u32(data, at + 4)? as usize;
        let variable_offset = read_u32(data, at + 8)? as usize;
        let mut variables = Vec::with_capacity(variable_count);
        for variable_index in 0..variable_count {
            let v = variable_offset + variable_index * variable_stride;
            variables.push(Variable {
                name: read_string(data, read_u32(data, v)? as usize)?,
                offset: read_u32(data, v + 4)?,
                size: read_u32(data, v + 8)?,
            });
        }
        reflection.constant_buffers.push(ConstantBuffer {
            name: read_string(data, read_u32(data, at)? as usize)?,
            size: read_u32(data, at + 12)?,
            variables,
        });
    }
    Some(())
}

fn count_targets(data: &[u8], stride: usize) -> u32 {
    let Some(count) = read_u32(data, 0) else { return 0 };
    let name_field = if stride == 28 { 4 } else { 0 };
    let mut targets = 0;
    for index in 0..count as usize {
        let at = 8 + index * stride;
        let Some(name_offset) = read_u32(data, at + name_field) else { break };
        if read_string(data, name_offset as usize).is_some_and(|n| n.eq_ignore_ascii_case("SV_Target")) {
            targets += 1;
        }
    }
    targets
}

fn read_u32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn read_string(data: &[u8], at: usize) -> Option<String> {
    let tail = data.get(at..)?;
    let end = tail.iter().position(|&b| b == 0)?;
    Some(String::from_utf8_lossy(&tail[..end]).into_owned())
}
