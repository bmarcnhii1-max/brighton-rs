use brighton_hooks::BrightonAudioBuffer;

#[test]
fn wait_requires_stereo_and_wakes_on_producer() {
    let queue = BrightonAudioBuffer::new();
    assert!(!queue.wait(0));
    queue.append(&[0.25], 48000);
    assert!(!queue.wait(0));

    let waiter = queue.clone();
    let handle = std::thread::spawn(move || waiter.wait(250));
    queue.append(&[-0.25], 48000);
    assert!(handle.join().unwrap());
    assert!(queue.wait(0));

    let mut output = [0.0f32; 2];
    let read = queue.read(&mut output);
    assert_eq!(read.count, 2);
    assert_eq!(output, [0.25, -0.25]);
    assert_eq!(read.rate, 48000);
    assert_eq!(read.dropped, 0);
    assert!(!queue.wait(1));
}

#[test]
fn bounded_queue_reports_dropped_samples_and_rate_changes_reset() {
    let queue = BrightonAudioBuffer::new();
    let input: Vec<f32> = (0..65538).map(|value| value as f32).collect();
    queue.append(&input, 48000);
    let mut output = [-1.0f32; 8];
    let result = queue.read(&mut output);
    assert_eq!(output, [2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0]);
    assert_eq!(result.dropped, 2);
    assert_eq!(result.count, 8);
    assert_eq!(result.rate, 48000);

    queue.append(&[0.25, -0.25], 44100);
    let changed = queue.read(&mut output);
    assert_eq!(changed.rate, 44100);
    assert_eq!(changed.count, 2);
    assert_eq!(&output[..2], &[0.25, -0.25]);
}

#[test]
fn read_keeps_odd_sample_tail_for_next_read() {
    let queue = BrightonAudioBuffer::new();
    queue.append(&[1.0, 2.0, 3.0], 48000);
    let mut three = [0.0f32; 3];
    let first = queue.read(&mut three);
    assert_eq!(first.count, 2);
    assert_eq!(&three[..2], &[1.0, 2.0]);
    let mut one = [0.0f32; 1];
    let second = queue.read(&mut one);
    assert_eq!(second.count, 0);
    assert!(!queue.wait(0));
    assert_eq!(one[0], 0.0);
}
