//! The GUI atlas's animated sprites, frame by frame (vanilla's or a Polytone `mode`'s).

impl super::HudRenderer {
    /// Shows each animated sprite's frame: its mcmeta's, or what its Polytone `mode` picks.
    pub(crate) fn animate(
        &mut self,
        uploads: &mut crate::gfx::upload::Uploads,
        encoder: &mut wgpu::CommandEncoder,
        tick: u64,
        animator: &crate::gfx::animate::SpriteAnimator,
    ) {
        // `HORIZON_HUD_ANIMATE` (R36H port): `off` keeps the GUI atlas's animated sprites on
        // their first frame; a number N moves them every N ticks, each to its tick's frame.
        // They are drawn on the CPU and copied one by one, every tick.
        static EVERY: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
        let every = *EVERY.get_or_init(|| {
            let every = match std::env::var("HORIZON_HUD_ANIMATE").as_deref() {
                Ok("off" | "0") => None,
                Ok(n) => Some(n.parse().ok().filter(|n| *n > 1).unwrap_or(1)),
                Err(_) => Some(1),
            };
            log::info!(
                "Horizon: {} animated GUI sprites, {}",
                self.sprite_animations.len(),
                every.map_or("kept still".to_owned(), |n| format!("moved every {n} tick(s)"))
            );
            every
        });
        let Some(every) = every else {
            return;
        };
        let tick = tick - tick % every;
        let inputs = animator.mode_inputs();
        let inputs = Some(&inputs);
        let Some(texture) = &self.atlas_texture else {
            return;
        };
        let mut uploaded = 0_usize;
        for (rect, animation, previous) in &mut self.sprite_animations {
            // `SpriteContents.AnimationState`: the frame from the mcmeta's
            // list, blended into the next one by the sub-frame's thousandths
            // when the sprite interpolates; or what a Polytone `mode` picks.
            let blend = animation.blend_with(tick, inputs);
            let state = (blend.frame, blend.next, blend.millis);
            if state == *previous {
                continue;
            }
            let (w, h) = rect.texels((texture.width(), texture.height()));
            let pixels = if blend.millis == 0 {
                animation.resized_pixels(blend.frame, w, h)
            } else {
                let current = animation.resized_pixels(blend.frame, w, h);
                let next = animation.resized_pixels(blend.next, w, h);
                let millis = blend.millis;
                current
                    .iter()
                    .zip(next)
                    .map(|(&a, b)| {
                        ((u32::from(a) * (1000 - millis) + u32::from(b) * millis + 500) / 1000)
                            as u8
                    })
                    .collect()
            };
            uploads.texture(
                encoder,
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: (rect.u0 * texture.width() as f32).round() as u32,
                        y: (rect.v0 * texture.height() as f32).round() as u32,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                w,
                h,
                &pixels,
            );
            *previous = state;
            uploaded += 1;
        }
        crate::gfx::note_hud_animation(uploaded);
    }
}
