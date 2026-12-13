// Drive the production player and pipe sink using tagged local audio.
use librespot::{
    core::{SpotifyUri, config::SessionConfig, session::Session},
    playback::{
        audio_backend,
        config::{AudioFormat, PlayerConfig},
        mixer::NoOpVolume,
        player::Player,
    },
};
use std::io::{self, BufRead};

#[tokio::main]
async fn main() {
    let mut arguments = std::env::args().skip(1);
    let pipe = arguments.next().unwrap();
    let config = PlayerConfig {
        local_file_directories: vec![arguments.next().unwrap().into()],
        ditherer: None,
        ..Default::default()
    };
    let backend = audio_backend::find(Some("pipe".to_string())).unwrap();
    let session = Session::new(SessionConfig::default(), None);
    let player = Player::new(config, session, Box::new(NoOpVolume), move || {
        backend(Some(pipe), AudioFormat::S16)
    });
    let track = |title: &str| {
        SpotifyUri::from_uri(&format!("spotify:local:Syren:Test:{title}:30")).unwrap()
    };
    println!("ready");
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        match line.as_str() {
            "pause" => player.pause(),
            "play" => player.play(),
            "stop" => player.stop(),
            "seek" => player.seek(12000),
            "preload" => player.preload(track("800")),
            title => player.load(track(title), true, 0),
        }
        println!("{line}");
    }
}
