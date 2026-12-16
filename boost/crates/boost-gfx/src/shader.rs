use anyhow::{anyhow, Context, Result};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

struct CacheEntry {
    mtime: SystemTime,
    bytes: Vec<u8>,
}

/// Loads HLSL from `shaders/`, compiles with D3DCompile, caches bytecode to
/// `%LOCALAPPDATA%/boost/cache`, and hot-reloads in debug builds when the file mtime changes.
pub struct ShaderCache {
    root: PathBuf,
    cache_dir: PathBuf,
    entries: HashMap<String, CacheEntry>,
}

impl ShaderCache {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let cache_dir = local.join("boost").join("cache");
        fs::create_dir_all(&cache_dir)
            .with_context(|| format!("creating shader cache dir {}", cache_dir.display()))?;
        Ok(Self {
            root,
            cache_dir,
            entries: HashMap::new(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn source_path(&self, file: &str) -> PathBuf {
        self.root.join(file)
    }

    /// Compile an HLSL entry point (`cs_5_0`, `vs_5_0`, `ps_5_0`). Returns DXBC bytecode.
    pub fn compile_shader(&mut self, file: &str, entry: &str, target: &str) -> Result<Vec<u8>> {
        let path = self.source_path(file);
        let meta =
            fs::metadata(&path).with_context(|| format!("shader not found: {}", path.display()))?;
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let key = format!("{file}:{entry}:{target}");

        if let Some(cached) = self.entries.get(&key) {
            if !cfg!(debug_assertions) || cached.mtime == mtime {
                return Ok(cached.bytes.clone());
            }
            tracing::debug!(shader = file, "shader changed on disk; recompiling");
        }

        let disk_key = self.disk_key(&path, entry, target, mtime);
        let cache_file = self.cache_dir.join(format!("{disk_key:016x}.cso"));
        let bytes = if let Ok(bytes) = fs::read(&cache_file) {
            if bytes.len() >= 4 {
                bytes
            } else {
                self.compile_to_disk(&path, file, entry, target, mtime, &cache_file)?
            }
        } else {
            self.compile_to_disk(&path, file, entry, target, mtime, &cache_file)?
        };

        self.entries.insert(
            key,
            CacheEntry {
                mtime,
                bytes: bytes.clone(),
            },
        );
        Ok(bytes)
    }

    fn compile_to_disk(
        &self,
        path: &Path,
        file: &str,
        entry: &str,
        target: &str,
        mtime: SystemTime,
        cache_file: &Path,
    ) -> Result<Vec<u8>> {
        let source = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let bytes = crate::util::compile_shader_bytes(&source, entry, target, file)?;
        if let Err(e) = fs::write(cache_file, &bytes) {
            tracing::warn!(error = %e, "could not write shader cache");
        }
        let _ = mtime;
        Ok(bytes)
    }

    fn disk_key(&self, path: &Path, entry: &str, target: &str, mtime: SystemTime) -> u64 {
        let mut h = DefaultHasher::new();
        path.hash(&mut h);
        entry.hash(&mut h);
        target.hash(&mut h);
        mtime
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
            .hash(&mut h);
        h.finish()
    }

    pub fn create_compute(
        &mut self,
        device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
        file: &str,
        entry: &str,
    ) -> Result<windows::Win32::Graphics::Direct3D11::ID3D11ComputeShader> {
        let bytes = self.compile_shader(file, entry, "cs_5_0")?;
        unsafe {
            let mut shader = None;
            device
                .CreateComputeShader(&bytes, None, Some(&mut shader))
                .with_context(|| format!("CreateComputeShader({file}, {entry})"))?;
            shader.ok_or_else(|| anyhow!("CreateComputeShader returned null"))
        }
    }

    pub fn create_vertex_shader(
        &mut self,
        device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
        file: &str,
        entry: &str,
    ) -> Result<(
        windows::Win32::Graphics::Direct3D11::ID3D11VertexShader,
        Vec<u8>,
    )> {
        let bytes = self.compile_shader(file, entry, "vs_5_0")?;
        unsafe {
            let mut shader = None;
            device
                .CreateVertexShader(&bytes, None, Some(&mut shader))
                .with_context(|| format!("CreateVertexShader({file}, {entry})"))?;
            let shader = shader.ok_or_else(|| anyhow!("CreateVertexShader returned null"))?;
            Ok((shader, bytes))
        }
    }

    pub fn create_pixel_shader(
        &mut self,
        device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
        file: &str,
        entry: &str,
    ) -> Result<windows::Win32::Graphics::Direct3D11::ID3D11PixelShader> {
        let bytes = self.compile_shader(file, entry, "ps_5_0")?;
        unsafe {
            let mut shader = None;
            device
                .CreatePixelShader(&bytes, None, Some(&mut shader))
                .with_context(|| format!("CreatePixelShader({file}, {entry})"))?;
            shader.ok_or_else(|| anyhow!("CreatePixelShader returned null"))
        }
    }
}
