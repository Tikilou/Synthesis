// SPDX-License-Identifier: AGPL-3.0-only
//! Vulkan 1.1 compute backend. Device, pipeline and buffers are exclusively
//! owned by the render worker; no GTK objects cross that thread boundary.
use super::dmabuf;
use ash::{Entry, vk};

pub enum Rendered {
    Host(Vec<u8>),
    Dma(dmabuf::Frame),
}
use std::{ffi::CStr, io::Cursor, mem::size_of, ptr};

type Result<T> = std::result::Result<T, String>;
fn error(e: impl std::fmt::Debug) -> String {
    format!("Vulkan : {e:?}")
}

struct Allocation {
    device: ash::Device,
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    capacity: vk::DeviceSize,
}
impl Allocation {
    fn new(
        device: &ash::Device,
        mem: &vk::PhysicalDeviceMemoryProperties,
        size: u64,
        flags: vk::MemoryPropertyFlags,
        prefer_cached: bool,
    ) -> Result<Self> {
        let mut a = Self {
            device: device.clone(),
            buffer: vk::Buffer::null(),
            memory: vk::DeviceMemory::null(),
            capacity: size,
        };
        // SAFETY: all handles belong to this live device, and the owning
        // worker has no outstanding submission when allocating buffers.
        unsafe {
            a.buffer = device
                .create_buffer(
                    &vk::BufferCreateInfo::default()
                        .size(size)
                        .usage(
                            vk::BufferUsageFlags::STORAGE_BUFFER
                                | vk::BufferUsageFlags::TRANSFER_SRC
                                | vk::BufferUsageFlags::TRANSFER_DST,
                        )
                        .sharing_mode(vk::SharingMode::EXCLUSIVE),
                    None,
                )
                .map_err(error)?;
            let req = device.get_buffer_memory_requirements(a.buffer);
            let index = (0..mem.memory_type_count)
                .filter(|&i| {
                    req.memory_type_bits & (1 << i) != 0
                        && mem.memory_types[i as usize].property_flags.contains(flags)
                })
                .min_by_key(|&i| {
                    u8::from(
                        prefer_cached
                            && !mem.memory_types[i as usize]
                                .property_flags
                                .contains(vk::MemoryPropertyFlags::HOST_CACHED),
                    )
                })
                .ok_or_else(|| "Vulkan : mémoire cohérente inaccessible".to_owned())?;
            a.memory = device
                .allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(req.size)
                        .memory_type_index(index),
                    None,
                )
                .map_err(error)?;
            device
                .bind_buffer_memory(a.buffer, a.memory, 0)
                .map_err(error)?;
        }
        Ok(a)
    }
    fn upload(&self, words: &[u32]) -> Result<()> {
        let len = std::mem::size_of_val(words);
        if len as u64 > self.capacity {
            return Err("Buffer Vulkan trop petit".into());
        }
        // SAFETY: mapped range is allocated, coherent, and not in use by GPU.
        unsafe {
            let mapped = self
                .device
                .map_memory(self.memory, 0, len as u64, vk::MemoryMapFlags::empty())
                .map_err(error)?;
            ptr::copy_nonoverlapping(words.as_ptr().cast::<u8>(), mapped.cast::<u8>(), len);
            self.device.unmap_memory(self.memory);
        }
        Ok(())
    }
    fn download(&self, len: usize) -> Result<Vec<u8>> {
        if len as u64 > self.capacity {
            return Err("Buffer Vulkan trop petit".into());
        }
        // SAFETY: caller has waited for the submission fence; host-coherent
        // memory plus the compute-to-host barrier makes writes visible.
        unsafe {
            let mapped = self
                .device
                .map_memory(self.memory, 0, len as u64, vk::MemoryMapFlags::empty())
                .map_err(error)?;
            let bytes = std::slice::from_raw_parts(mapped.cast::<u8>(), len).to_vec();
            self.device.unmap_memory(self.memory);
            Ok(bytes)
        }
    }
}
impl Drop for Allocation {
    fn drop(&mut self) {
        // SAFETY: worker synchronizes before dropping allocations. Vulkan
        // permits null handles for destruction and free.
        unsafe {
            self.device.destroy_buffer(self.buffer, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

struct Instance {
    // Keep the loader resident until after all instance/device functions.
    _entry: Entry,
    raw: ash::Instance,
}
impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: the device owner has already been destroyed.
        unsafe {
            self.raw.destroy_instance(None);
        }
    }
}

/// Compile a validated embedded compute module and release its temporary
/// shader handle even when pipeline construction fails.
fn create_pipeline(
    device: &ash::Device,
    layout: vk::PipelineLayout,
    bytes: &[u8],
) -> Result<vk::Pipeline> {
    let words = ash::util::read_spv(&mut Cursor::new(bytes)).map_err(error)?;
    // SAFETY: layout and device are live; shader code has the same descriptor
    // interface. All partial handles are destroyed on errors.
    unsafe {
        let shader = device
            .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)
            .map_err(error)?;
        let stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(shader)
            .name(c"main");
        let result = device.create_compute_pipelines(
            vk::PipelineCache::null(),
            &[vk::ComputePipelineCreateInfo::default()
                .stage(stage)
                .layout(layout)],
            None,
        );
        device.destroy_shader_module(shader, None);
        match result {
            Ok(p) => Ok(p[0]),
            Err((partial, e)) => {
                for p in partial {
                    device.destroy_pipeline(p, None);
                }
                Err(error(e))
            }
        }
    }
}
pub struct Renderer {
    instance: Instance,
    device: ash::Device,
    memory: vk::PhysicalDeviceMemoryProperties,
    max_buffer: u64,
    queue: vk::Queue,
    descriptor_layout: vk::DescriptorSetLayout,
    descriptor_pool: vk::DescriptorPool,
    descriptors: vk::DescriptorSet,
    dma_descriptors: vk::DescriptorSet,
    pipeline_layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    particles: vk::Pipeline,
    particle_bins: vk::Pipeline,
    fluid_pipeline: vk::Pipeline,
    ambient: vk::Pipeline,
    bloom: vk::Pipeline,
    composite: vk::Pipeline,
    composite_dma: vk::Pipeline,
    dma_capable: bool,
    queue_family: u32,
    command_pool: vk::CommandPool,
    command: vk::CommandBuffer,
    fence: vk::Fence,
    queries: vk::QueryPool,
    timestamp_bits: u32,
    timestamp_period: f32,
    pub stage_ms: [f64; 7],
    pub cpu_ms: [f64; 5],
    input: Option<Allocation>,
    output: Option<Allocation>,
    readback: Option<Allocation>,
    light: Option<Allocation>,
    sparks: Option<Allocation>,
    fluid: Option<Allocation>,
    fluid_style: Option<super::preferences::Preset>,
    last_simulation: Option<std::time::Instant>,
    particles_initialized: bool,
    pub name: String,
}
impl Renderer {
    pub fn new() -> Result<Self> {
        if !cfg!(target_endian = "little") {
            return Err("Vulkan : architecture big-endian non prise en charge".into());
        }
        // SAFETY: ash retains the dynamically loaded Vulkan entry library.
        let entry = unsafe { Entry::load() }.map_err(error)?;
        let app = vk::ApplicationInfo::default()
            .application_name(c"Synthesis")
            .api_version(vk::API_VERSION_1_1);
        let raw = unsafe {
            entry.create_instance(
                &vk::InstanceCreateInfo::default().application_info(&app),
                None,
            )
        }
        .map_err(error)?;
        let instance = Instance { _entry: entry, raw };
        let mut candidates = Vec::new();
        // SAFETY: enumeration and queries use the instance's physical devices.
        unsafe {
            for physical in instance.raw.enumerate_physical_devices().map_err(error)? {
                let p = instance.raw.get_physical_device_properties(physical);
                if p.api_version < vk::API_VERSION_1_1
                    || p.device_type == vk::PhysicalDeviceType::CPU
                    || p.limits.max_per_stage_descriptor_storage_buffers < 5
                    || p.limits.max_descriptor_set_storage_buffers < 5
                {
                    continue;
                }
                if let Some((family, queue_properties)) = instance
                    .raw
                    .get_physical_device_queue_family_properties(physical)
                    .iter()
                    .enumerate()
                    .find(|(_, q)| {
                        q.queue_count > 0 && q.queue_flags.contains(vk::QueueFlags::COMPUTE)
                    })
                {
                    let priority = if p.device_type == vk::PhysicalDeviceType::DISCRETE_GPU {
                        0
                    } else {
                        1
                    };
                    candidates.push((
                        priority,
                        physical,
                        family as u32,
                        p,
                        queue_properties.timestamp_valid_bits,
                    ));
                }
            }
        }
        candidates.sort_by_key(|v| v.0);
        let (_, physical, family, properties, timestamp_bits) = candidates
            .into_iter()
            .next()
            .ok_or_else(|| "Aucun GPU Vulkan 1.1 matériel disponible".to_owned())?;
        let name = unsafe { CStr::from_ptr(properties.device_name.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let queues = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(family)
            .queue_priorities(&[1.])];
        let mut dma_capable = dmabuf::extensions_supported(&instance.raw, physical)
            && dmabuf::format_supported(&instance.raw, physical);
        let extensions: Vec<_> = dmabuf::EXTENSIONS
            .into_iter()
            .chain([ash::ext::queue_family_foreign::NAME])
            .map(|n| n.as_ptr())
            .collect();
        let device = unsafe {
            let base = vk::DeviceCreateInfo::default().queue_create_infos(&queues);
            if dma_capable {
                match instance.raw.create_device(
                    physical,
                    &base.enabled_extension_names(&extensions),
                    None,
                ) {
                    Ok(device) => Ok(device),
                    Err(_) => {
                        dma_capable = false;
                        instance.raw.create_device(physical, &base, None)
                    }
                }
            } else {
                instance.raw.create_device(physical, &base, None)
            }
        }
        .map_err(error)?;
        let queue = unsafe { device.get_device_queue(family, 0) };
        let memory = unsafe { instance.raw.get_physical_device_memory_properties(physical) };
        // Null-initialize owned handles before the fallible setup, so Drop
        // also covers partially constructed devices and shader failures.
        let mut this = Self {
            instance,
            device,
            memory,
            max_buffer: u64::from(properties.limits.max_storage_buffer_range),
            queue,
            descriptor_layout: vk::DescriptorSetLayout::null(),
            descriptor_pool: vk::DescriptorPool::null(),
            descriptors: vk::DescriptorSet::null(),
            dma_descriptors: vk::DescriptorSet::null(),
            pipeline_layout: vk::PipelineLayout::null(),
            pipeline: vk::Pipeline::null(),
            particles: vk::Pipeline::null(),
            particle_bins: vk::Pipeline::null(),
            fluid_pipeline: vk::Pipeline::null(),
            ambient: vk::Pipeline::null(),
            bloom: vk::Pipeline::null(),
            composite: vk::Pipeline::null(),
            composite_dma: vk::Pipeline::null(),
            dma_capable,
            queue_family: family,
            command_pool: vk::CommandPool::null(),
            command: vk::CommandBuffer::null(),
            fence: vk::Fence::null(),
            queries: vk::QueryPool::null(),
            timestamp_bits,
            timestamp_period: properties.limits.timestamp_period,
            stage_ms: [0.; 7],
            cpu_ms: [0.; 5],
            input: None,
            output: None,
            readback: None,
            light: None,
            sparks: None,
            fluid: None,
            fluid_style: None,
            last_simulation: None,
            particles_initialized: false,
            name,
        };
        this.setup(family)?;
        Ok(this)
    }
    fn setup(&mut self, family: u32) -> Result<()> {
        let mut bindings = [0, 1, 2, 3, 4]
            .map(|binding| {
                vk::DescriptorSetLayoutBinding::default()
                    .binding(binding)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::COMPUTE)
            })
            .to_vec();
        if self.dma_capable {
            bindings.push(
                vk::DescriptorSetLayoutBinding::default()
                    .binding(5)
                    .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::COMPUTE),
            );
        }
        let d = &self.device;
        // SAFETY: all pipeline resources use this device and matching shader
        // bindings. Every successful allocation is immediately owned.
        unsafe {
            self.descriptor_layout = d
                .create_descriptor_set_layout(
                    &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                    None,
                )
                .map_err(error)?;
            let layouts = [self.descriptor_layout];
            let push = [vk::PushConstantRange::default()
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
                .offset(0)
                .size(4)];
            self.pipeline_layout = d
                .create_pipeline_layout(
                    &vk::PipelineLayoutCreateInfo::default()
                        .set_layouts(&layouts)
                        .push_constant_ranges(&push),
                    None,
                )
                .map_err(error)?;
            self.particles =
                create_pipeline(d, self.pipeline_layout, include_bytes!("particles.spv"))?;
            self.particle_bins =
                create_pipeline(d, self.pipeline_layout, include_bytes!("particle_bins.spv"))?;
            self.fluid_pipeline =
                create_pipeline(d, self.pipeline_layout, include_bytes!("fluid.spv"))?;
            self.ambient = create_pipeline(d, self.pipeline_layout, include_bytes!("ambient.spv"))?;
            self.pipeline = create_pipeline(d, self.pipeline_layout, include_bytes!("scene.spv"))?;
            self.bloom =
                create_pipeline(d, self.pipeline_layout, include_bytes!("post_bloom.spv"))?;
            self.composite = create_pipeline(
                d,
                self.pipeline_layout,
                include_bytes!("post_composite.spv"),
            )?;
            if self.dma_capable {
                match create_pipeline(
                    d,
                    self.pipeline_layout,
                    include_bytes!("post_composite_dma.spv"),
                ) {
                    Ok(p) => self.composite_dma = p,
                    Err(e) => {
                        eprintln!("{e}");
                        self.dma_capable = false;
                    }
                }
            }
            // If the image layout was created, reserve the corresponding
            // descriptor even when the optional shader failed to compile.
            let set_count = if self.dma_capable { 2 } else { 1 };
            let mut pool = vec![
                vk::DescriptorPoolSize::default()
                    .ty(vk::DescriptorType::STORAGE_BUFFER)
                    .descriptor_count(5 * set_count),
            ];
            if bindings.len() == 6 {
                pool.push(
                    vk::DescriptorPoolSize::default()
                        .ty(vk::DescriptorType::STORAGE_IMAGE)
                        .descriptor_count(set_count),
                );
            }
            self.descriptor_pool = d
                .create_descriptor_pool(
                    &vk::DescriptorPoolCreateInfo::default()
                        .max_sets(set_count)
                        .pool_sizes(&pool),
                    None,
                )
                .map_err(error)?;
            // Keep the host set free of temporary exported image views.
            // Some drivers retain descriptor BO references even for shader-
            // unused bindings. Never bind a set with a stale image descriptor
            // when switching from DMA-BUF to the host resolve path.
            let set_layouts = vec![self.descriptor_layout; set_count as usize];
            let sets = d
                .allocate_descriptor_sets(
                    &vk::DescriptorSetAllocateInfo::default()
                        .descriptor_pool(self.descriptor_pool)
                        .set_layouts(&set_layouts),
                )
                .map_err(error)?;
            self.descriptors = sets[0];
            if self.dma_capable {
                self.dma_descriptors = sets[1];
            }
            self.command_pool = d
                .create_command_pool(
                    &vk::CommandPoolCreateInfo::default()
                        .queue_family_index(family)
                        .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                    None,
                )
                .map_err(error)?;
            self.command = d
                .allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(self.command_pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(1),
                )
                .map_err(error)?[0];
            if self.timestamp_bits > 0 && std::env::var_os("OSYN_VULKAN_PROFILE").is_some() {
                self.queries = d
                    .create_query_pool(
                        &vk::QueryPoolCreateInfo::default()
                            .query_type(vk::QueryType::TIMESTAMP)
                            .query_count(8),
                        None,
                    )
                    .map_err(error)?;
            }
            self.fence = d
                .create_fence(&vk::FenceCreateInfo::default(), None)
                .map_err(error)?;
        }
        Ok(())
    }
    pub fn reset_simulation(&mut self) {
        self.fluid_style = None;
        self.last_simulation = None;
        self.particles_initialized = false;
    }
    #[cfg(test)]
    pub fn render(&mut self, scene: &super::scene::Scene) -> Result<Vec<u8>> {
        match self.render_frame(scene, false)? {
            Rendered::Host(bytes) => Ok(bytes),
            Rendered::Dma(_) => unreachable!(),
        }
    }
    pub fn render_frame(
        &mut self,
        scene: &super::scene::Scene,
        request_dma: bool,
    ) -> Result<Rendered> {
        use super::preferences::Preset;
        let begin = std::time::Instant::now();
        let mut words = scene.pack()?;
        let packed = std::time::Instant::now();
        let dma = if request_dma && self.dma_capable {
            match dmabuf::Image::new(
                &self.device,
                &self.memory,
                self.queue_family,
                scene.width,
                scene.height,
            ) {
                Ok(image) => match image.export(&self.instance.raw) {
                    Ok(frame) => Some((image, frame)),
                    Err(e) => {
                        eprintln!("{e}; repli mémoire hôte");
                        self.dma_capable = false;
                        None
                    }
                },
                Err(e) => {
                    eprintln!("{e}; repli mémoire hôte");
                    self.dma_capable = false;
                    None
                }
            }
        } else {
            None
        };
        let simulate = matches!(scene.prefs.preset, Preset::Fire | Preset::Liquid)
            && scene.prefs.effects.0[3] > 0
            && scene.prefs.effects.0[10] > 0;
        let now = std::time::Instant::now();
        let clear_fluid = simulate && self.fluid_style != Some(scene.prefs.preset);
        let dt = self.last_simulation.map_or(1. / 60., |last| {
            now.duration_since(last)
                .as_secs_f32()
                .clamp(0.001, 1. / 30.)
        });
        let reset_particles = !self.particles_initialized;
        self.particles_initialized = true;
        words[23] = dt.to_bits();
        self.fluid_style = simulate.then_some(scene.prefs.preset);
        self.last_simulation = Some(now);
        let input_size = (words.len() * size_of::<u32>()) as u64;
        let output_size = u64::from(scene.width) * u64::from(scene.height) * 4;
        let host_output_size = if dma.is_some() { 4 } else { output_size };
        // One FP16 RGBA plane, two bloom and two ambient quarter-size planes.
        // The intermediate radiance never leaves device-local memory.
        let bw = scene.width.div_ceil(4);
        let bh = scene.height.div_ceil(4);
        let reference_count = u64::from(words[5] - words[4]);
        let light_size =
            output_size * 2 + u64::from(bw) * u64::from(bh) * 32 + reference_count * 16;
        // Fixed six-plane simulation grid, independent of screen size.
        const FLUID_BYTES: u64 = (128 * 72 * 16 * 6 + 128 * 72) * 16;
        // Three 24-particle cohorts per pitch, four vec4s per particle.
        // Fixed capacity keeps simulation state valid across scene changes.
        let spark_size = 128u64 * 3 * 24 * 4 * 16;
        if [input_size, output_size, light_size, spark_size, FLUID_BYTES]
            .iter()
            .any(|&s| s > self.max_buffer)
        {
            return Err("Limite des buffers Vulkan dépassée".into());
        }
        let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        for (allocation, size, flags, prefer_cached) in [
            (&mut self.input, input_size, host, false),
            (
                &mut self.output,
                host_output_size,
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
                false,
            ),
            (&mut self.readback, host_output_size, host, true),
            (
                &mut self.fluid,
                FLUID_BYTES,
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
                false,
            ),
            (
                &mut self.sparks,
                spark_size,
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
                false,
            ),
            (
                &mut self.light,
                light_size,
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
                false,
            ),
        ] {
            if allocation.as_ref().is_none_or(|a| a.capacity < size) {
                let capacity = size.next_power_of_two().min(self.max_buffer);
                *allocation = Some(Allocation::new(
                    &self.device,
                    &self.memory,
                    capacity,
                    flags,
                    prefer_cached,
                )?);
            }
        }
        let input = self.input.as_ref().unwrap();
        let output = self.output.as_ref().unwrap();
        let readback = self.readback.as_ref().unwrap();
        let light = self.light.as_ref().unwrap();
        input.upload(&words)?;
        let uploaded = std::time::Instant::now();
        let in_info = [vk::DescriptorBufferInfo::default()
            .buffer(input.buffer)
            .offset(0)
            .range(input_size)];
        let out_info = [vk::DescriptorBufferInfo::default()
            .buffer(output.buffer)
            .offset(0)
            .range(host_output_size)];
        let light_info = [vk::DescriptorBufferInfo::default()
            .buffer(light.buffer)
            .offset(0)
            .range(light_size)];
        let spark_info = [vk::DescriptorBufferInfo::default()
            .buffer(self.sparks.as_ref().unwrap().buffer)
            .range(spark_size)];
        let fluid_info = [vk::DescriptorBufferInfo::default()
            .buffer(self.fluid.as_ref().unwrap().buffer)
            .range(FLUID_BYTES)];
        let descriptors = if dma.is_some() {
            self.dma_descriptors
        } else {
            self.descriptors
        };
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(descriptors)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&in_info),
            vk::WriteDescriptorSet::default()
                .dst_set(descriptors)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&out_info),
            vk::WriteDescriptorSet::default()
                .dst_set(descriptors)
                .dst_binding(2)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&light_info),
            vk::WriteDescriptorSet::default()
                .dst_set(descriptors)
                .dst_binding(3)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&spark_info),
            vk::WriteDescriptorSet::default()
                .dst_set(descriptors)
                .dst_binding(4)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&fluid_info),
        ];
        let recorded;
        let completed;
        // SAFETY: one worker owns the queue; previous render returned only
        // after its fence. The buffers stay alive through GPU completion.
        unsafe {
            let d = &self.device;
            d.update_descriptor_sets(&writes, &[]);
            if let Some((image, _)) = &dma {
                let info = [vk::DescriptorImageInfo::default()
                    .image_view(image.view)
                    .image_layout(vk::ImageLayout::GENERAL)];
                d.update_descriptor_sets(
                    &[vk::WriteDescriptorSet::default()
                        .dst_set(descriptors)
                        .dst_binding(5)
                        .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                        .image_info(&info)],
                    &[],
                );
            }
            d.reset_command_buffer(self.command, vk::CommandBufferResetFlags::empty())
                .map_err(error)?;
            d.begin_command_buffer(
                self.command,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )
            .map_err(error)?;
            if self.queries != vk::QueryPool::null() {
                d.cmd_reset_query_pool(self.command, self.queries, 0, 8);
            }
            let stamp = |i| {
                if self.queries != vk::QueryPool::null() {
                    d.cmd_write_timestamp(
                        self.command,
                        vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                        self.queries,
                        i,
                    );
                }
            };
            stamp(0);
            d.cmd_bind_pipeline(self.command, vk::PipelineBindPoint::COMPUTE, self.particles);
            d.cmd_bind_descriptor_sets(
                self.command,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline_layout,
                0,
                &[descriptors],
                &[],
            );
            d.cmd_push_constants(
                self.command,
                self.pipeline_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                &u32::from(reset_particles).to_ne_bytes(),
            );
            d.cmd_dispatch(self.command, (128u32 * 3 * 24).div_ceil(64), 1, 1);
            let compute_barrier = vk::MemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE);
            let sync = || {
                d.cmd_pipeline_barrier(
                    self.command,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[compute_barrier],
                    &[],
                    &[],
                )
            };
            sync();
            d.cmd_bind_pipeline(
                self.command,
                vk::PipelineBindPoint::COMPUTE,
                self.particle_bins,
            );
            d.cmd_dispatch(self.command, (words[2] * words[3]).div_ceil(64), 1, 1);
            sync();
            stamp(1);
            if simulate {
                d.cmd_bind_pipeline(
                    self.command,
                    vk::PipelineBindPoint::COMPUTE,
                    self.fluid_pipeline,
                );
                let step = |pass: u32| {
                    d.cmd_push_constants(
                        self.command,
                        self.pipeline_layout,
                        vk::ShaderStageFlags::COMPUTE,
                        0,
                        &pass.to_ne_bytes(),
                    );
                    d.cmd_dispatch(
                        self.command,
                        128u32.div_ceil(8),
                        72u32.div_ceil(4),
                        if pass == 6 { 1 } else { 16u32.div_ceil(2) },
                    );
                    sync();
                };
                if clear_fluid {
                    step(0);
                }
                step(1);
                step(2);
                // The 128×72×16 fluid grid has a fixed cost even when
                // adaptive resolution is reduced. Retain all six pressure
                // iterations at High, and use fewer at smaller extents.
                let pairs = match scene.prefs.quality {
                    super::preferences::Quality::High => 6,
                    super::preferences::Quality::Balanced => 4,
                    super::preferences::Quality::Economy => 2,
                    super::preferences::Quality::Auto
                        if scene.width <= 1100 || scene.height <= 620 =>
                    {
                        2
                    }
                    super::preferences::Quality::Auto
                        if scene.width <= 1700 || scene.height <= 960 =>
                    {
                        4
                    }
                    _ => 6,
                };
                for _ in 0..pairs {
                    step(3);
                    step(4);
                }
                step(5);
                step(6);
            }
            stamp(2);
            d.cmd_bind_pipeline(self.command, vk::PipelineBindPoint::COMPUTE, self.ambient);
            d.cmd_dispatch(self.command, bw.div_ceil(8), bh.div_ceil(8), 1);
            sync();
            stamp(3);
            d.cmd_bind_pipeline(self.command, vk::PipelineBindPoint::COMPUTE, self.pipeline);
            d.cmd_dispatch(
                self.command,
                scene.width.div_ceil(8),
                scene.height.div_ceil(8),
                1,
            );
            sync();
            stamp(4);
            d.cmd_bind_pipeline(self.command, vk::PipelineBindPoint::COMPUTE, self.bloom);
            for pass in 0u32..3 {
                d.cmd_push_constants(
                    self.command,
                    self.pipeline_layout,
                    vk::ShaderStageFlags::COMPUTE,
                    0,
                    &pass.to_ne_bytes(),
                );
                d.cmd_dispatch(self.command, bw.div_ceil(8), bh.div_ceil(8), 1);
                sync();
            }
            stamp(5);
            if let Some((image, _)) = &dma {
                image.begin(self.command);
            }
            d.cmd_bind_pipeline(
                self.command,
                vk::PipelineBindPoint::COMPUTE,
                if dma.is_some() {
                    self.composite_dma
                } else {
                    self.composite
                },
            );
            d.cmd_dispatch(
                self.command,
                scene.width.div_ceil(8),
                scene.height.div_ceil(8),
                1,
            );
            if let Some((image, _)) = &dma {
                image.release(self.command);
                stamp(6);
            } else {
                // Final native-resolution pixels are written into device-local
                // memory. Transfer them in one contiguous copy rather than
                // individual shader stores across a potentially slow PCIe BAR.
                let barrier = vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_READ);
                d.cmd_pipeline_barrier(
                    self.command,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[barrier],
                    &[],
                    &[],
                );
                stamp(6);
                d.cmd_copy_buffer(
                    self.command,
                    output.buffer,
                    readback.buffer,
                    &[vk::BufferCopy::default().size(output_size)],
                );
                let barrier = vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::HOST_READ);
                d.cmd_pipeline_barrier(
                    self.command,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::HOST,
                    vk::DependencyFlags::empty(),
                    &[barrier],
                    &[],
                    &[],
                );
            }
            stamp(7);
            d.end_command_buffer(self.command).map_err(error)?;
            recorded = std::time::Instant::now();
            d.reset_fences(&[self.fence]).map_err(error)?;
            d.queue_submit(
                self.queue,
                &[vk::SubmitInfo::default().command_buffers(&[self.command])],
                self.fence,
            )
            .map_err(error)?;
            if let Err(e) = d.wait_for_fences(&[self.fence], true, 3_000_000_000) {
                // The temporary export image must not be dropped while a
                // timed-out submission still owns it.
                let _ = d.device_wait_idle();
                return Err(error(e));
            }
            completed = std::time::Instant::now();
            if self.queries != vk::QueryPool::null() {
                let mut ticks = [0u64; 8];
                d.get_query_pool_results(
                    self.queries,
                    0,
                    &mut ticks,
                    vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
                )
                .map_err(error)?;
                let mask = u64::MAX >> (64 - self.timestamp_bits.min(64));
                for (i, pair) in ticks.windows(2).enumerate() {
                    self.stage_ms[i] = (pair[1].wrapping_sub(pair[0]) & mask) as f64
                        * f64::from(self.timestamp_period)
                        / 1e6;
                }
            }
        }
        let result = if let Some((_image, frame)) = dma {
            // The fd is published only after GPU completion and ownership release.
            Ok(Rendered::Dma(frame))
        } else {
            readback.download(output_size as usize).map(Rendered::Host)
        };
        self.cpu_ms = [
            packed.duration_since(begin),
            uploaded.duration_since(packed),
            recorded.duration_since(uploaded),
            completed.duration_since(recorded),
            completed.elapsed(),
        ]
        .map(|d| d.as_secs_f64() * 1000.);
        result
    }
}
impl Drop for Renderer {
    fn drop(&mut self) {
        // SAFETY: no other thread uses the device. Wait before freeing even
        // after a failed/timed-out submit; this can only block the worker.
        unsafe {
            let d = &self.device;
            let _ = d.device_wait_idle();
            self.input.take();
            self.output.take();
            self.readback.take();
            self.light.take();
            self.sparks.take();
            self.fluid.take();
            d.destroy_query_pool(self.queries, None);
            d.destroy_fence(self.fence, None);
            d.destroy_command_pool(self.command_pool, None);
            d.destroy_descriptor_pool(self.descriptor_pool, None);
            d.destroy_pipeline(self.pipeline, None);
            d.destroy_pipeline(self.bloom, None);
            d.destroy_pipeline(self.particles, None);
            d.destroy_pipeline(self.particle_bins, None);
            d.destroy_pipeline(self.fluid_pipeline, None);
            d.destroy_pipeline(self.ambient, None);
            d.destroy_pipeline(self.composite, None);
            d.destroy_pipeline(self.composite_dma, None);
            d.destroy_pipeline_layout(self.pipeline_layout, None);
            d.destroy_descriptor_set_layout(self.descriptor_layout, None);
            d.destroy_device(None);
        }
        // The instance (and loader) is still alive until field drop.
        let _ = &self.instance;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cinema::{
        preferences::Preferences,
        scene::{Primitive, Scene, Shape},
    };
    /// A dense, deterministic performance scene: 52 white keys, black keys,
    /// 112 descending bars and eight simultaneous impacts.
    fn concert_scene(width: u32, height: u32) -> Scene {
        use crate::cinema::preferences::{Background, Mode, Preset};
        let mut scene = Scene {
            width,
            height,
            prefs: Preferences {
                mode: Mode::Cinematic,
                background: Background::Animated,
                preset: Preset::Neon,
                ..Preferences::default()
            },
            time: 1.25,
            items: vec![],
            media: None,
            attacks: None,
        };
        let colors = [
            [0.18, 0.65, 1., 1.],
            [0.16, 0.95, 0.73, 1.],
            [0.82, 0.28, 0.94, 1.],
        ];
        for i in 0..112 {
            let key = (i * 19 + 7) % 52;
            let x = (key as f32 + 0.08) / 52.;
            let y = ((i * 37) % 680) as f32 / 1000.;
            let h = (0.045 + ((i * 13) % 150) as f32 / 1000.).min(0.805 - y);
            scene.push(Primitive::new(
                [x, y, 0.84 / 52., h],
                colors[i % 3],
                Shape::Bar,
            ));
        }
        scene.push(Primitive::new(
            [0., 0.81, 1., 0.19],
            [0.025, 0.028, 0.04, 1.],
            Shape::Case,
        ));
        for i in 0..52 {
            let mut key = Primitive::new(
                [i as f32 / 52., 0.81, 0.97 / 52., 0.185],
                colors[i % 3],
                Shape::WhiteKey,
            );
            if i % 7 == 0 {
                key.strength = 1.;
            }
            scene.push(key);
        }
        for i in 0..51 {
            if ![2, 6].contains(&(i % 7)) {
                scene.push(Primitive::new(
                    [(i as f32 + 0.67) / 52., 0.81, 0.62 / 52., 0.114],
                    [0.2, 0.5, 1., 1.],
                    Shape::BlackKey,
                ));
            }
        }
        for i in 0..8 {
            let center = (i * 7) as f32 / 52. + 0.5 / 52.;
            let mut impact = Primitive::new(
                [center - 0.065, 0.595, 0.13, 0.287],
                colors[i % 3],
                Shape::Impact,
            );
            impact.strength = 0.85;
            impact.age = 0.18 + i as f32 * 0.07;
            impact.seed = i as f32 * 17.0;
            scene.push(impact);
        }
        scene
    }

    #[test]
    fn cinema_vulkan_dmabuf_export() {
        if std::env::var_os("OSYN_VULKAN_DMA_TEST").is_none() {
            return;
        }
        let mut renderer = Renderer::new().unwrap();
        if !renderer.dma_capable {
            println!("{}: linear RGBA storage DMA-BUF unavailable", renderer.name);
            return;
        }
        let scene = concert_scene(641, 481);
        for _ in 0..4 {
            let Rendered::Dma(frame) = renderer.render_frame(&scene, true).unwrap() else {
                panic!("export negotiated but fell back")
            };
            use std::os::fd::AsRawFd;
            assert_eq!((frame.width, frame.height), (641, 481));
            assert!(frame.stride >= 641 * 4);
            assert!(unsafe { libc::fcntl(frame.fd.as_raw_fd(), libc::F_GETFD) } >= 0);
            println!(
                "{}: DMA-BUF {}x{}, stride {}, offset {}",
                renderer.name, frame.width, frame.height, frame.stride, frame.offset
            );
        }
    }
    #[test]
    fn cinema_vulkan_dmabuf_benchmark_and_lifetime() {
        if std::env::var_os("OSYN_VULKAN_DMA_TEST").is_none() {
            return;
        }
        let mut renderer = Renderer::new().unwrap();
        if !renderer.dma_capable {
            println!("{}: DMA-BUF unavailable", renderer.name);
            return;
        }
        use std::os::fd::AsRawFd;
        let mut retained = Vec::new();
        for (width, height) in [(1024, 768), (1920, 1080), (2560, 1440), (3840, 2160)] {
            let mut scene = concert_scene(width, height);
            let mut samples = Vec::new();
            for i in 0..17 {
                scene.time += 0.016;
                let start = std::time::Instant::now();
                let Rendered::Dma(frame) = renderer.render_frame(&scene, true).unwrap() else {
                    panic!("unexpected DMA-BUF fallback")
                };
                if i > 0 {
                    samples.push(start.elapsed().as_secs_f64() * 1000.);
                }
                if i == 16 {
                    retained.push(frame);
                }
            }
            samples.sort_by(f64::total_cmp);
            println!(
                "{} DMA-BUF {width}x{height}: median {:.2} ms, p95 {:.2} ms (producer only)",
                renderer.name,
                (samples[7] + samples[8]) / 2.,
                samples[15]
            );
        }
        let unique: std::collections::BTreeSet<_> =
            retained.iter().map(|f| f.fd.as_raw_fd()).collect();
        assert_eq!(unique.len(), retained.len());
        drop(renderer);
        for frame in retained {
            assert!(unsafe { libc::fcntl(frame.fd.as_raw_fd(), libc::F_GETFD) } >= 0);
        }
    }

    #[test]
    fn cinema_vulkan_dmabuf_independent_import_pixels() {
        if std::env::var_os("OSYN_VULKAN_DMA_TEST").is_none() {
            return;
        }
        let mut producer = Renderer::new().unwrap();
        if !producer.dma_capable {
            println!("{}: DMA-BUF unavailable", producer.name);
            return;
        }
        let mut scene = concert_scene(641, 481);
        scene.prefs.particles = false;
        let expected = producer.render(&scene).unwrap();
        let Rendered::Dma(frame) = producer.render_frame(&scene, true).unwrap() else {
            panic!("export fallback")
        };
        drop(producer);
        let consumer = Renderer::new().unwrap();
        let image = dmabuf::Image::import_for_test(
            &consumer.instance.raw,
            &consumer.device,
            &consumer.memory,
            consumer.queue_family,
            &frame,
        )
        .unwrap();
        drop(frame);
        let staging = Allocation::new(
            &consumer.device,
            &consumer.memory,
            expected.len() as u64,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            true,
        )
        .unwrap();
        unsafe {
            let d = &consumer.device;
            d.begin_command_buffer(
                consumer.command,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )
            .unwrap();
            image.copy_for_test(consumer.command, staging.buffer);
            d.end_command_buffer(consumer.command).unwrap();
            d.queue_submit(
                consumer.queue,
                &[vk::SubmitInfo::default().command_buffers(&[consumer.command])],
                consumer.fence,
            )
            .unwrap();
            let result = d.wait_for_fences(&[consumer.fence], true, 3_000_000_000);
            if result.is_err() {
                let _ = d.device_wait_idle();
            }
            result.unwrap();
        }
        let actual = staging.download(expected.len()).unwrap();
        let mismatches = actual
            .as_chunks::<4>()
            .0
            .iter()
            .zip(expected.as_chunks::<4>().0.iter())
            .filter(|(rgba, bgra)| {
                rgba[0].abs_diff(bgra[2]) > 1
                    || rgba[1].abs_diff(bgra[1]) > 1
                    || rgba[2].abs_diff(bgra[0]) > 1
                    || rgba[3] != bgra[3]
            })
            .count();
        assert_eq!(mismatches, 0, "independent DMA-BUF import corrupted pixels");
        println!(
            "{}: independent VkDevice import, {} pixels preserved after producer destruction",
            consumer.name,
            actual.len() / 4
        );
    }
    #[test]
    fn cinema_vulkan_gdk_import_and_render() {
        if std::env::var_os("OSYN_GDK_DMA_TEST").is_none() {
            return;
        }
        use gtk4::{self as gtk, prelude::*};
        gtk::init().unwrap();
        let window = gtk::Window::new();
        let drawing = gtk::DrawingArea::new();
        window.set_default_size(641, 481);
        window.set_child(Some(&drawing));
        window.present();
        let context = gtk::glib::MainContext::default();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < until {
            while context.pending() {
                context.iteration(false);
            }
            if drawing.native().and_then(|n| n.renderer()).is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let gsk = window.renderer().expect("realized GSK renderer");
        println!("GSK renderer: {}", gsk.type_().name());
        assert!(
            super::super::presentation::supported(&drawing),
            "GDK does not advertise a Vulkan DMA-BUF presentation path"
        );
        let mut renderer = Renderer::new().unwrap();
        assert!(renderer.dma_capable, "Vulkan producer cannot export");
        let mut scene = concert_scene(641, 481);
        scene.prefs.particles = false;
        let expected = renderer.render(&scene).unwrap();
        let Rendered::Dma(frame) = renderer.render_frame(&scene, true).unwrap() else {
            panic!("export fallback")
        };
        let texture = super::super::presentation::import(frame).unwrap();
        // Retain the immutable external payload after all producer handles
        // (including VkDevice) have been released.
        drop(renderer);
        let mut decoded = vec![0; expected.len()];
        texture.download(&mut decoded, 641 * 4);
        let assert_pixels = |actual: &[u8]| {
            let bad = expected
                .iter()
                .zip(actual)
                .filter(|(a, b)| a.abs_diff(**b) > 2)
                .count();
            assert!(bad < expected.len() / 1000, "{bad} mismatching channels");
        };
        assert_pixels(&decoded);
        let snapshot = gtk::Snapshot::new();
        let bounds = gtk::graphene::Rect::new(0., 0., 641., 481.);
        snapshot.append_texture(&texture, &bounds);
        let node = snapshot.to_node().unwrap();
        drop(texture);
        let drawn = gsk.render_texture(&node, Some(&bounds));
        drawn.download(&mut decoded, 641 * 4);
        assert_pixels(&decoded);
        // Also submit the node through the live widget/window.
        let picture = gtk::Picture::for_paintable(&drawn);
        window.set_child(Some(&picture));
        while context.pending() {
            context.iteration(false);
        }
        window.close();
        println!("DMA-BUF import, external-memory lifetime, pixel parity, and GSK render PASS");
    }
    #[test]
    fn cinema_vulkan_all_styles_distinct() {
        if std::env::var_os("OSYN_VULKAN_TEST").is_none() {
            return;
        }
        use crate::cinema::preferences::{Background, Preset};
        let mut renderer = Renderer::new().unwrap();
        let mut scene = concert_scene(641, 481);
        scene.prefs.background = Background::Animated;
        let mut previous = Vec::<Vec<u8>>::new();
        for preset in [
            Preset::Neon,
            Preset::Crystal,
            Preset::Fire,
            Preset::Liquid,
            Preset::Minimal,
            Preset::Glass,
            Preset::Metal,
        ] {
            scene.prefs.preset = preset;
            scene.prefs.effects = crate::cinema::preferences::Effects::for_preset(preset);
            renderer.reset_simulation();
            let mut pixels = Vec::new();
            let mut times = Vec::new();
            for _ in 0..12 {
                renderer.last_simulation =
                    Some(std::time::Instant::now() - std::time::Duration::from_millis(16));
                let at = std::time::Instant::now();
                pixels = renderer.render(&scene).unwrap();
                times.push(at.elapsed().as_secs_f64() * 1000.);
            }
            assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
            for other in &previous {
                assert_ne!(&pixels, other, "indistinguishable style: {:?}", preset);
            }
            times.sort_by(f64::total_cmp);
            println!(
                "{} {:?} 641x481: median {:.2} ms",
                renderer.name,
                preset,
                (times[5] + times[6]) / 2.
            );
            if let Some(dir) = std::env::var_os("OSYN_VULKAN_CAPTURE") {
                let mut ppm = b"P6\n641 481\n255\n".to_vec();
                for p in pixels.as_chunks::<4>().0 {
                    ppm.extend([p[2], p[1], p[0]]);
                }
                std::fs::write(
                    std::path::PathBuf::from(dir).join(format!("style-{preset:?}.ppm")),
                    ppm,
                )
                .unwrap();
            }
            previous.push(pixels);
        }
    }
    #[test]
    fn cinema_factory_4k_and_camera_composite() {
        if std::env::var_os("OSYN_STUDIO_FINAL_TEST").is_none() {
            return;
        }
        use crate::cinema::preferences::{Effects, Preset};
        let mut renderer = Renderer::new().unwrap();
        assert!(renderer.dma_capable);
        for &preset in Preset::ALL {
            let mut scene = concert_scene(3840, 2160);
            scene.prefs.preset = preset;
            scene.prefs.effects = Effects::for_preset(preset);
            renderer.reset_simulation();
            let mut times = Vec::new();
            for i in 0..25 {
                scene.time += 0.016;
                renderer.last_simulation =
                    Some(std::time::Instant::now() - std::time::Duration::from_millis(16));
                let at = std::time::Instant::now();
                assert!(matches!(
                    renderer.render_frame(&scene, true).unwrap(),
                    Rendered::Dma(_)
                ));
                if i >= 5 {
                    times.push(at.elapsed().as_secs_f64() * 1000.);
                }
            }
            times.sort_by(f64::total_cmp);
            println!(
                "{} factory {:?} 4K DMA-BUF median {:.2} ms p95 {:.2} ms",
                renderer.name,
                preset,
                (times[9] + times[10]) / 2.,
                times[18]
            );
            if let Some(dir) = std::env::var_os("OSYN_VULKAN_CAPTURE") {
                let mut preview = concert_scene(1920, 1080);
                preview.prefs = scene.prefs;
                let pixels = renderer.render(&preview).unwrap();
                let mut ppm = b"P6\n1920 1080\n255\n".to_vec();
                for p in pixels.as_chunks::<4>().0 {
                    ppm.extend([p[2], p[1], p[0]]);
                }
                std::fs::write(
                    std::path::PathBuf::from(dir).join(format!("factory-{preset:?}.ppm")),
                    ppm,
                )
                .unwrap();
            }
        }
        // Exercise the camera compositing branch without opening a real
        // camera or exposing private imagery. Color quadrants and key mask
        // make coordinate, crop and overlay errors observable.
        let mut scene = Scene {
            width: 320,
            height: 240,
            prefs: Preferences::default(),
            time: 0.,
            items: vec![],
            media: None,
            attacks: None,
        };
        scene.prefs.effects.0[0] = 0;
        scene.prefs.particles = false;
        scene.media = Some(crate::cinema::media::Frame {
            width: 4,
            height: 4,
            pixels: std::sync::Arc::from([0xff0000ffu32; 16]),
            camera: true,
            crop: [0., 0., 1., 1.],
        });
        scene.push(Primitive::new([0., 0.5, 1., 0.5], [1.; 4], Shape::Camera));
        renderer.reset_simulation();
        let pixels = renderer.render(&scene).unwrap();
        let at = |x: usize, y: usize| &pixels[(y * 320 + x) * 4..(y * 320 + x) * 4 + 4];
        assert!(at(100, 180)[2] > 200 && at(100, 180)[0] < 30);
        assert!(at(100, 30)[2] < 100);
        println!("Synthetic camera frame compositing PASS");
    }
    #[test]
    fn cinema_vulkan_concert_benchmark() {
        if std::env::var_os("OSYN_VULKAN_BENCH").is_none() {
            return;
        }
        let mut renderer = Renderer::new().unwrap();
        let output = std::env::var_os("OSYN_VULKAN_CAPTURE").map(std::path::PathBuf::from);
        for (w, h) in [
            (1024, 768),
            (1920, 1080),
            (2560, 1440),
            (3840, 2160),
            (321, 241),
        ] {
            let mut scene = concert_scene(w, h);
            let _ = renderer.render(&scene).unwrap();
            let mut times = vec![];
            let mut frame = Vec::new();
            for i in 0..6 {
                scene.time += i as f32 * 0.016;
                let start = std::time::Instant::now();
                frame = renderer.render(&scene).unwrap();
                times.push(start.elapsed().as_secs_f64() * 1000.);
            }
            times.sort_by(f64::total_cmp);
            assert_eq!(frame.len(), (w * h * 4) as usize);
            assert!(frame.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
            println!(
                "{} {w}x{h}: median {:.2} ms, max {:.2} ms; GPU + CPU scene pack/readback",
                renderer.name,
                (times[2] + times[3]) / 2.,
                times[5]
            );
            if renderer.queries != vk::QueryPool::null() {
                println!(
                    "GPU stages (particles,fluid,ambient,scene,bloom,resolve,copy): {:?} ms",
                    renderer.stage_ms.map(|v| (v * 100.).round() / 100.)
                );
                println!(
                    "CPU wall stages (pack,upload,record,wait,download): {:?} ms",
                    renderer.cpu_ms.map(|v| (v * 100.).round() / 100.)
                );
            }
            if let Some(dir) = &output {
                let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
                for p in frame.as_chunks::<4>().0 {
                    ppm.extend([p[2], p[1], p[0]]);
                }
                std::fs::write(dir.join(format!("concert-{w}x{h}.ppm")), ppm).unwrap();
            }
        }
        let mut scene = concert_scene(321, 241);
        let with = renderer.render(&scene).unwrap();
        scene.prefs.particles = false;
        let without = renderer.render(&scene).unwrap();
        assert_ne!(with, without, "particle pass must affect the raster");
    }
    // Only test code reads simulation buffers. The live renderer never
    // downloads fluid or particle fields.
    fn simulation_readback(
        renderer: &Renderer,
        buffer: vk::Buffer,
        offset: u64,
        size: u64,
    ) -> Vec<f32> {
        let staging = Allocation::new(
            &renderer.device,
            &renderer.memory,
            size,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            true,
        )
        .unwrap();
        unsafe {
            let d = &renderer.device;
            d.reset_command_buffer(renderer.command, vk::CommandBufferResetFlags::empty())
                .unwrap();
            d.begin_command_buffer(
                renderer.command,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )
            .unwrap();
            let before = vk::MemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                .dst_access_mask(vk::AccessFlags::TRANSFER_READ);
            d.cmd_pipeline_barrier(
                renderer.command,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[before],
                &[],
                &[],
            );
            d.cmd_copy_buffer(
                renderer.command,
                buffer,
                staging.buffer,
                &[vk::BufferCopy::default().src_offset(offset).size(size)],
            );
            let after = vk::MemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                .dst_access_mask(vk::AccessFlags::HOST_READ);
            d.cmd_pipeline_barrier(
                renderer.command,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::HOST,
                vk::DependencyFlags::empty(),
                &[after],
                &[],
                &[],
            );
            d.end_command_buffer(renderer.command).unwrap();
            d.reset_fences(&[renderer.fence]).unwrap();
            d.queue_submit(
                renderer.queue,
                &[vk::SubmitInfo::default().command_buffers(&[renderer.command])],
                renderer.fence,
            )
            .unwrap();
            let result = d.wait_for_fences(&[renderer.fence], true, 3_000_000_000);
            if result.is_err() {
                let _ = d.device_wait_idle();
            }
            result.unwrap();
        }
        staging
            .download(size as usize)
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| f32::from_ne_bytes(*p))
            .collect()
    }
    #[test]
    fn cinema_gpu_fluid_persists_after_source_removal_and_resets() {
        if std::env::var_os("OSYN_VULKAN_TEST").is_none() {
            return;
        }
        use crate::cinema::preferences::{Background, Preset};
        let mut renderer = Renderer::new().unwrap();
        let mut scene = Scene {
            width: 321,
            height: 241,
            prefs: Preferences {
                preset: Preset::Liquid,
                background: Background::Dark,
                particles: false,
                ..Preferences::default()
            },
            time: 0.,
            items: vec![],
            media: None,
            attacks: None,
        };
        let empty = renderer.render(&scene).unwrap();
        let mut impact = Primitive::new(
            [0.32, 0.42, 0.36, 0.40],
            [0.16, 0.85, 1., 1.],
            Shape::Impact,
        );
        impact.strength = 1.;
        impact.seed = 60.;
        scene.push(impact);
        for _ in 0..18 {
            renderer.last_simulation =
                Some(std::time::Instant::now() - std::time::Duration::from_millis(16));
            renderer.render(&scene).unwrap();
        }
        // Demonstrate that the GPU actually evolved a 3D vector field,
        // rather than projecting a 2D simulation through cosmetic layers.
        let cells = 128usize * 72 * 16;
        let fields = simulation_readback(
            &renderer,
            renderer.fluid.as_ref().unwrap().buffer,
            0,
            (cells * 2 * 16) as u64,
        );
        assert!(fields.iter().all(|v| v.is_finite()));
        let depth_motion = fields[..cells * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|v| v[2].abs() > 0.01)
            .count();
        assert!(depth_motion > 100, "no significant depth velocity");
        let layers = fields[cells * 4..]
            .as_chunks::<{ 128 * 72 * 4 }>()
            .0
            .iter()
            .filter(|layer| layer.as_chunks::<4>().0.iter().any(|v| v[3] > 0.01))
            .count();
        assert!(
            layers >= 6,
            "density must occupy multiple genuine depth layers"
        );
        println!(
            "3D field: {depth_motion} moving depth voxels across {layers}/16 populated slices"
        );
        scene.items.clear();
        let residual = renderer.render(&scene).unwrap();
        let changed = residual
            .as_chunks::<4>()
            .0
            .iter()
            .zip(empty.as_chunks::<4>().0.iter())
            .filter(|(a, b)| a[0].abs_diff(b[0]) > 2 || a[1].abs_diff(b[1]) > 2)
            .count();
        assert!(changed > 20, "persistent fluid visible in {changed} pixels");
        renderer.reset_simulation();
        assert_eq!(
            renderer.render(&scene).unwrap(),
            empty,
            "reset must clear the persistent density"
        );
        println!("Fluid persistence: {changed} residual pixels after removing all sources");
    }
    #[test]
    fn cinema_gpu_particle_cohorts_survive_reattack() {
        if std::env::var_os("OSYN_VULKAN_TEST").is_none() {
            return;
        }
        let mut renderer = Renderer::new().unwrap();
        let mut scene = Scene {
            width: 640,
            height: 480,
            prefs: Preferences::default(),
            time: 0.,
            items: vec![],
            media: None,
            attacks: None,
        };
        let mut impact = Primitive::new(
            [0.27, 0.42, 0.46, 0.40],
            [0.18, 0.65, 1., 1.],
            Shape::Impact,
        );
        impact.seed = 60.;
        impact.age = 0.29;
        impact.strength = 1.;
        scene.push(impact);
        renderer.render(&scene).unwrap();
        scene.items[0].age = 0.;
        // A changed scene index must not destroy the older cohort.
        scene.items.insert(
            0,
            Primitive::new([0.05, 0.05, 0.01, 0.01], [1.; 4], Shape::Bar),
        );
        renderer.last_simulation =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(16));
        let retained = renderer.render(&scene).unwrap();
        renderer.reset_simulation();
        let new_only = renderer.render(&scene).unwrap();
        assert_ne!(retained, new_only, "previous burst must survive reattack");
        println!("Particle cohorts retained across reattack and reordered scene");
    }
    #[test]
    fn cinema_gpu_explicit_attack_cohorts_in_one_frame() {
        if std::env::var_os("OSYN_VULKAN_TEST").is_none() {
            return;
        }
        use crate::cinema::attacks::WireAttack;
        let mut renderer = Renderer::new().unwrap();
        let mut scene = Scene {
            width: 640,
            height: 480,
            prefs: Preferences::default(),
            time: 0.,
            items: vec![],
            media: None,
            attacks: Some(vec![]),
        };
        let mut hit = Primitive::new(
            [0.27, 0.42, 0.46, 0.40],
            [0.18, 0.65, 1., 1.],
            Shape::Impact,
        );
        hit.seed = 60.;
        hit.strength = 1.;
        scene.push(hit);
        let colors = [[1., 0., 0., 1.], [0., 1., 0., 1.], [0., 0., 1., 1.]];
        scene.attacks = Some(
            colors
                .into_iter()
                .enumerate()
                .map(|(i, color)| WireAttack {
                    pitch: 60,
                    serial: i as u32 + 1,
                    age: 0.20 - i as f32 * 0.04,
                    color,
                    strength: 0.9,
                })
                .collect(),
        );
        renderer.render(&scene).unwrap();
        let fields = simulation_readback(
            &renderer,
            renderer.sparks.as_ref().unwrap().buffer,
            (60 * 72 * 64) as u64,
            (72 * 64) as u64,
        );
        for cohort in 0..3usize {
            let at = cohort * 24 * 16;
            let expected = if cohort == 0 { 3 } else { cohort };
            assert_eq!(fields[at + 13], expected as f32);
            let rgb = fields[at + 14] as u32;
            assert_eq!(rgb, 0xffu32 << (8 * (expected - 1)));
            assert!(fields[at + 5] > 0.);
        }
        println!(
            "Three rapid same-pitch attacks in one submitted frame retain serial and RGB in all GPU cohorts"
        );
    }
    // Explicitly enabled for a hardware test, never silently passes on llvmpipe.
    #[test]
    fn cinema_vulkan_hardware_render() {
        if std::env::var_os("OSYN_VULKAN_TEST").is_none() {
            return;
        }
        let mut renderer = Renderer::new().unwrap();
        let mut scene = Scene {
            width: 320,
            height: 240,
            prefs: Preferences::default(),
            time: 0.,
            items: vec![],
            media: None,
            attacks: None,
        };
        scene.push(Primitive::new(
            [0.2, 0.1, 0.12, 0.5],
            [0.12, 0.65, 1., 1.],
            Shape::Bar,
        ));
        let mut hit = Primitive::new([0.05, 0.4, 0.4, 0.5], [0.12, 0.65, 1., 1.], Shape::Impact);
        hit.strength = 1.;
        scene.push(hit);
        let frame = renderer.render(&scene).unwrap();
        assert_eq!(frame.len(), 320 * 240 * 4);
        assert!(frame.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        let pixel = |x: usize, y: usize| &frame[(y * 320 + x) * 4..(y * 320 + x) * 4 + 4];
        assert!(pixel(80, 60)[0] > pixel(300, 10)[0] + 50);
        println!("Vulkan matériel : {}", renderer.name);
    }
}
