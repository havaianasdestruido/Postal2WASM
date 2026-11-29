//! Frame graph do renderer WebGPU (Fase 06) — logica pura.
//!
//! O frame graph descreve os render targets (cena HDR, profundidade,
//! bloom em meia resolucao, superficie) e os passes (ceu, opaco,
//! transparente, bloom, composicao, canvas) com suas dependencias de
//! leitura/escrita. [`FrameGraph::topological_order`] ordena os passes
//! (Kahn) e [`FrameGraph::validate`] rejeita grafos invalidos (passo que
//! le antes de escrever, target sem dono, ciclo).
//!
//! A execucao em si vive em `renderer/gpu.rs` (wasm32); aqui fica o
//! planejamento testavel no host.

use super::options::RenderOptions;

/// Formato de um render target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetFormat {
    /// Cena HDR (linear, para bloom + tonemap).
    Rgba16Float,
    /// Profundidade.
    Depth32Float,
    /// Superficie sRGB do canvas.
    Surface,
}

/// Tipo de render target do frame graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetKind {
    SceneHdr,
    Depth,
    BloomA,
    BloomB,
    Surface,
}

/// Descricao de um render target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderTargetDesc {
    pub kind: TargetKind,
    pub width: u32,
    pub height: u32,
    pub format: TargetFormat,
    /// Amostras MSAA (1 = sem MSAA).
    pub samples: u32,
}

/// Tipo de pass do frame graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassKind {
    Sky,
    Opaque,
    Transparent,
    BloomBright,
    BloomBlur,
    Composite,
    Canvas,
}

/// Descricao de um pass (le/escreve targets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassDesc {
    pub name: &'static str,
    pub kind: PassKind,
    pub reads: Vec<TargetKind>,
    pub writes: Vec<TargetKind>,
}

/// Frame graph planejado para um tamanho de tela + opcoes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameGraph {
    pub targets: Vec<RenderTargetDesc>,
    pub passes: Vec<PassDesc>,
}

impl FrameGraph {
    /// Planeja o grafo para `screen_w x screen_h` (pixels de dispositivo).
    pub fn build(screen_w: u32, screen_h: u32, opts: &RenderOptions) -> Self {
        let (w, h) = opts.internal_size(screen_w, screen_h);
        let w = w.max(1);
        let h = h.max(1);
        // Somente 1 ou 4 amostras (as garantidas pelo WebGPU).
        let msaa = opts.clamped().msaa_samples;
        let bloom_w = (w / 2).max(1);
        let bloom_h = (h / 2).max(1);
        let targets = vec![
            RenderTargetDesc {
                kind: TargetKind::SceneHdr,
                width: w,
                height: h,
                format: TargetFormat::Rgba16Float,
                samples: msaa,
            },
            RenderTargetDesc {
                kind: TargetKind::Depth,
                width: w,
                height: h,
                format: TargetFormat::Depth32Float,
                samples: msaa,
            },
            RenderTargetDesc {
                kind: TargetKind::BloomA,
                width: bloom_w,
                height: bloom_h,
                format: TargetFormat::Rgba16Float,
                samples: 1,
            },
            RenderTargetDesc {
                kind: TargetKind::BloomB,
                width: bloom_w,
                height: bloom_h,
                format: TargetFormat::Rgba16Float,
                samples: 1,
            },
            RenderTargetDesc {
                kind: TargetKind::Surface,
                width: screen_w.max(1),
                height: screen_h.max(1),
                format: TargetFormat::Surface,
                samples: 1,
            },
        ];
        let mut passes = vec![
            PassDesc {
                name: "sky",
                kind: PassKind::Sky,
                reads: vec![],
                writes: vec![TargetKind::SceneHdr, TargetKind::Depth],
            },
            PassDesc {
                name: "opaque",
                kind: PassKind::Opaque,
                reads: vec![],
                writes: vec![TargetKind::SceneHdr, TargetKind::Depth],
            },
            PassDesc {
                name: "transparent",
                kind: PassKind::Transparent,
                reads: vec![],
                writes: vec![TargetKind::SceneHdr],
            },
        ];
        if opts.bloom_enabled {
            passes.push(PassDesc {
                name: "bloom-bright",
                kind: PassKind::BloomBright,
                reads: vec![TargetKind::SceneHdr],
                writes: vec![TargetKind::BloomA],
            });
            passes.push(PassDesc {
                name: "bloom-blur-h",
                kind: PassKind::BloomBlur,
                reads: vec![TargetKind::BloomA],
                writes: vec![TargetKind::BloomB],
            });
            passes.push(PassDesc {
                name: "bloom-blur-v",
                kind: PassKind::BloomBlur,
                reads: vec![TargetKind::BloomB],
                writes: vec![TargetKind::BloomA],
            });
        }
        let composite_reads = if opts.bloom_enabled {
            vec![TargetKind::SceneHdr, TargetKind::BloomA]
        } else {
            vec![TargetKind::SceneHdr]
        };
        passes.push(PassDesc {
            name: "composite",
            kind: PassKind::Composite,
            reads: composite_reads,
            writes: vec![TargetKind::Surface],
        });
        passes.push(PassDesc {
            name: "canvas",
            kind: PassKind::Canvas,
            reads: vec![],
            writes: vec![TargetKind::Surface],
        });
        Self { targets, passes }
    }

    /// Busca a descricao de um target.
    pub fn target(&self, kind: TargetKind) -> Option<&RenderTargetDesc> {
        self.targets.iter().find(|t| t.kind == kind)
    }

    /// Ordena os passes por dependencias (Kahn).
    ///
    /// Um pass depende do **ultimo** pass que escreveu cada target que ele
    /// le (produtor da versao lida). Anti-dependencias — um pass que le um
    /// target antes de outro reescreve-lo — nao criam aresta, senao o
    /// ping-pong do bloom (`A->B->A`) seria um ciclo falso.
    ///
    /// Retorna os indices dos passes em ordem de execucao, ou `None` quando
    /// algum pass le um target que ninguem escreveu antes.
    pub fn topological_order(&self) -> Option<Vec<usize>> {
        let n = self.passes.len();
        let mut deps: Vec<Vec<usize>> = vec![Vec::new(); n];
        // Ultimo escritor de cada target, na ordem declarada.
        let mut last_writer: Vec<(TargetKind, usize)> = Vec::new();
        for i in 0..n {
            for read in &self.passes[i].reads {
                let producer = last_writer
                    .iter()
                    .rev()
                    .find(|(kind, _)| kind == read)
                    .map(|(_, j)| *j);
                match producer {
                    Some(j) => {
                        if !deps[i].contains(&j) {
                            deps[i].push(j);
                        }
                    }
                    // Leitura antes de qualquer escrita: grafo invalido.
                    None => return None,
                }
            }
            for write in &self.passes[i].writes {
                last_writer.push((*write, i));
            }
        }
        // Kahn (todas as arestas apontam para passes anteriores, entao o
        // grafo e aciclico por construcao).
        let mut order = Vec::with_capacity(n);
        let mut done = vec![false; n];
        loop {
            let mut progressed = false;
            for i in 0..n {
                if done[i] {
                    continue;
                }
                if deps[i].iter().all(|&d| done[d]) {
                    done[i] = true;
                    order.push(i);
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }
        if order.len() == n {
            Some(order)
        } else {
            None
        }
    }

    /// Valida o grafo (targets conhecidos, ordem valida, sem leitura
    /// antes da escrita).
    pub fn validate(&self) -> Result<(), String> {
        for pass in &self.passes {
            for kind in pass.reads.iter().chain(pass.writes.iter()) {
                if self.target(*kind).is_none() {
                    return Err(format!(
                        "pass '{}' usa target desconhecido: {kind:?}",
                        pass.name
                    ));
                }
            }
        }
        let order = self
            .topological_order()
            .ok_or_else(|| "frame graph invalido (leitura antes de escrita)".to_string())?;
        // Toda leitura deve ter um escritor anterior na ordem.
        let mut written: Vec<TargetKind> = Vec::new();
        for &idx in &order {
            let pass = &self.passes[idx];
            for read in &pass.reads {
                if !written.contains(read) {
                    return Err(format!(
                        "pass '{}' le {:?} antes de qualquer escrita",
                        pass.name, read
                    ));
                }
            }
            for write in &pass.writes {
                if !written.contains(write) {
                    written.push(*write);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::options::RenderOptions;

    #[test]
    fn build_creates_all_targets_and_passes() {
        let opts = RenderOptions::default_game();
        let graph = FrameGraph::build(1920, 1080, &opts);
        assert_eq!(graph.targets.len(), 5);
        assert!(graph.target(TargetKind::SceneHdr).is_some());
        assert!(graph.target(TargetKind::Depth).is_some());
        assert!(graph.target(TargetKind::Surface).is_some());
        // Com bloom: 8 passes (sky, opaque, transparent, 3 bloom, composite, canvas).
        assert_eq!(graph.passes.len(), 8);
        assert!(graph.validate().is_ok());
    }

    #[test]
    fn build_without_bloom_has_fewer_passes() {
        let opts = RenderOptions {
            bloom_enabled: false,
            ..RenderOptions::default_game()
        };
        let graph = FrameGraph::build(1920, 1080, &opts);
        assert_eq!(graph.passes.len(), 5);
        assert!(graph.validate().is_ok());
    }

    #[test]
    fn topological_order_respects_dependencies() {
        let opts = RenderOptions::default_game();
        let graph = FrameGraph::build(1920, 1080, &opts);
        let order = graph.topological_order().expect("grafo aciclico");
        let pos = |name: &str| -> usize {
            order
                .iter()
                .position(|&i| graph.passes[i].name == name)
                .expect("pass existe")
        };
        assert!(pos("sky") < pos("bloom-bright"));
        assert!(pos("opaque") < pos("bloom-bright"));
        assert!(pos("bloom-bright") < pos("bloom-blur-h"));
        assert!(pos("bloom-blur-h") < pos("bloom-blur-v"));
        assert!(pos("bloom-blur-v") < pos("composite"));
        assert!(pos("composite") < pos("canvas"));
    }

    #[test]
    fn internal_resolution_scales_targets() {
        let opts = RenderOptions {
            internal_resolution_scale: 0.5,
            ..RenderOptions::default_game()
        };
        let graph = FrameGraph::build(1920, 1080, &opts);
        let scene = graph.target(TargetKind::SceneHdr).expect("cena");
        assert_eq!((scene.width, scene.height), (960, 540));
        // Bloom em meia resolucao da cena.
        let bloom = graph.target(TargetKind::BloomA).expect("bloom");
        assert_eq!((bloom.width, bloom.height), (480, 270));
        // Superficie sempre em resolucao cheia.
        let surface = graph.target(TargetKind::Surface).expect("superficie");
        assert_eq!((surface.width, surface.height), (1920, 1080));
    }

    #[test]
    fn validate_rejects_read_before_write() {
        let graph = FrameGraph {
            targets: vec![RenderTargetDesc {
                kind: TargetKind::SceneHdr,
                width: 64,
                height: 64,
                format: TargetFormat::Rgba16Float,
                samples: 1,
            }],
            passes: vec![PassDesc {
                name: "reader",
                kind: PassKind::Composite,
                reads: vec![TargetKind::SceneHdr],
                writes: vec![],
            }],
        };
        assert!(graph.validate().is_err());
    }

    #[test]
    fn validate_rejects_unknown_target() {
        let graph = FrameGraph {
            targets: vec![],
            passes: vec![PassDesc {
                name: "p",
                kind: PassKind::Sky,
                reads: vec![],
                writes: vec![TargetKind::SceneHdr],
            }],
        };
        assert!(graph.validate().is_err());
    }
}
