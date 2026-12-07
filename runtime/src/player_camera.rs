//! Ponte entre a entrada do navegador (Fase 07) e a camera do renderer.
//!
//! O `renderer::input::CameraController` foi escrito na Fase 04 como camera
//! de depuracao (voar, sem colisao). Na Fase 07 o jogador anda com as
//! constantes do `Pawn` do fork e colide com o mundo, entao o movimento passa
//! a vir de [`crate::player::PlayerMotion`]. Este modulo concentra essa
//! conversao para o `app.rs` nao repetir matematica de rotador.
//!
//! Tudo aqui e Rust puro e testado no host (nenhum `web-sys`).

use crate::player::PlayerMotion;
use crate::renderer::camera::Camera;

/// Copia posicao e rotacao do [`PlayerMotion`] para a camera do renderer.
///
/// A camera usa a posicao dos **olhos** (com o `EyeHeight` do `Pawn`) e o
/// rotador de visao interpolado pelo `alpha` do loop fixo (`loop_timing`), o
/// que remove o serrilhado entre ticks de 60 Hz e frames de 144 Hz.
pub fn sync_camera(camera: &mut Camera, motion: &PlayerMotion, alpha: f32) {
    let eye = motion.interpolated_eye(alpha);
    let view = motion.interpolated_view(alpha);
    camera.position = eye;
    camera.rotation = view;
}

/// Aplica o balanco de caminhada (`bob`) na altura dos olhos, em unidades UE2.
///
/// O `Pawn.uc` do fork usa `BobTime`/`Bob`; aqui reaproveitamos o mesmo
/// acumulador do [`crate::player::PlayerMotion`] e somamos um deslocamento
/// vertical pequeno (a camera continua olhando para o mesmo alvo — o bob e
/// aplicado so na posicao, nao na rotacao, para nao causar nausea).
pub fn apply_bob(camera: &mut Camera, motion: &PlayerMotion) {
    camera.position[2] += motion.bob_offset();
}

/// Aplica um *kick* de recuo na camera (arma disparada).
pub fn apply_recoil(camera: &mut Camera, pitch_uru: i32) {
    let (pitch, yaw, roll) = camera.rotation;
    let signed = if pitch > 32768 { pitch - 65536 } else { pitch };
    camera.rotation = (
        crate::renderer::input::wrap_uru((signed - pitch_uru).clamp(-16384, 16384)),
        yaw,
        roll,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::{PawnPhysics, PlayerState};

    fn motion_at(pos: [f32; 3], view: (i32, i32, i32)) -> PlayerMotion {
        let mut m = PlayerMotion::new(PawnPhysics::default());
        m.current = PlayerState::spawn(pos, view);
        m.previous = m.current;
        m
    }

    #[test]
    fn camera_follows_the_eye_position() {
        let motion = motion_at([100.0, 200.0, 0.0], (0, 16384, 0));
        let mut camera = Camera::default();
        sync_camera(&mut camera, &motion, 0.0);
        assert_eq!(camera.position[0], 100.0);
        assert_eq!(camera.position[1], 200.0);
        // Altura dos olhos do `Pawn` (64) acima dos pes.
        assert_eq!(camera.position[2], motion.physics.eye_height);
        assert_eq!(camera.rotation, (0, 16384, 0));
    }

    #[test]
    fn alpha_moves_the_camera_between_the_two_last_ticks() {
        let mut motion = motion_at([0.0, 0.0, 0.0], (0, 0, 0));
        motion.previous.position = [0.0, 0.0, 0.0];
        motion.current.position = [100.0, 0.0, 0.0];
        let mut camera = Camera::default();
        sync_camera(&mut camera, &motion, 0.5);
        assert!((camera.position[0] - 50.0).abs() < 1e-3);
    }

    #[test]
    fn crouching_lowers_the_camera() {
        let mut motion = motion_at([0.0, 0.0, 0.0], (0, 0, 0));
        let mut camera = Camera::default();
        sync_camera(&mut camera, &motion, 0.0);
        let standing = camera.position[2];
        motion.current.crouched = true;
        motion.previous.crouched = true;
        sync_camera(&mut camera, &motion, 0.0);
        assert!(camera.position[2] < standing);
    }

    #[test]
    fn recoil_pushes_the_pitch_up_within_limits() {
        let mut camera = Camera {
            rotation: (0, 0, 0),
            ..Camera::default()
        };
        apply_recoil(&mut camera, 500);
        let signed = if camera.rotation.0 > 32768 {
            camera.rotation.0 - 65536
        } else {
            camera.rotation.0
        };
        assert_eq!(signed, -500);
        // Nao passa de -16384 (olhando para baixo).
        for _ in 0..100 {
            apply_recoil(&mut camera, 1000);
        }
        let signed = if camera.rotation.0 > 32768 {
            camera.rotation.0 - 65536
        } else {
            camera.rotation.0
        };
        assert_eq!(signed, -16384);
    }

    #[test]
    fn bob_is_only_applied_while_walking() {
        let mut motion = motion_at([0.0, 0.0, 0.0], (0, 0, 0));
        motion.bob_time = 0.0;
        let mut camera = Camera::default();
        sync_camera(&mut camera, &motion, 0.0);
        let base = camera.position[2];
        apply_bob(&mut camera, &motion);
        assert_eq!(camera.position[2], base);
        // 1/8 de ciclo = pico do seno (0.25 cairia no zero do cruzamento).
        motion.bob_time = 0.125;
        apply_bob(&mut camera, &motion);
        assert!((camera.position[2] - base).abs() > 0.0);
        assert!((camera.position[2] - base).abs() <= 3.01);
    }
}
