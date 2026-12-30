// macOS 14+, select a specific UVC device. No microphone, output paths or default camera.
import AVFoundation
import CoreImage
import Foundation

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(1)
}

let args = Array(CommandLine.arguments.dropFirst())
let devices = AVCaptureDevice.DiscoverySession(
    deviceTypes: [.external], mediaType: .video, position: .unspecified
).devices
let permission = AVCaptureDevice.authorizationStatus(for: .video)
if args == ["list"] {
    let list: [[String:Any]] = devices.map { device in
        let sizes = device.formats.map { format in
            let size = CMVideoFormatDescriptionGetDimensions(format.formatDescription)
            return [Int(size.width), Int(size.height)]
        }
        return ["id": device.uniqueID, "name": device.localizedName, "sizes": Array(Set(sizes))]
    }
    let record: [String:Any] = ["devices": list, "permission": permission.rawValue]
    FileHandle.standardOutput.write(try JSONSerialization.data(withJSONObject: record))
    exit(0)
}

guard args.count == 4, args[0] == "capture", let w = Int32(args[2]), let h = Int32(args[3]),
      let camera = devices.first(where: { $0.uniqueID == args[1] }) else { fail("CAMERA_NOT_BOUND") }
guard let format = camera.formats.first(where: {
    let d = CMVideoFormatDescriptionGetDimensions($0.formatDescription)
    return d.width == w && d.height == h
}) else { fail("PRESET_UNAVAILABLE") }

if permission == .notDetermined {
    let done = DispatchSemaphore(value: 0)
    AVCaptureDevice.requestAccess(for: .video) { _ in done.signal() }
    if done.wait(timeout: .now()+25) == .timedOut { fail("CAMERA_PERMISSION_PENDING") }
}
guard AVCaptureDevice.authorizationStatus(for: .video) == .authorized else { fail("CAMERA_PERMISSION_DENIED") }

final class Frame: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate {
    let w, h: Int32
    init(width: Int32, height: Int32) { w = width; h = height }
    var first: TimeInterval?
    var count = 0
    var received = "none"
    let ready = DispatchSemaphore(value: 0)
    var jpeg: Data?
    func captureOutput(_ output: AVCaptureOutput, didOutput sampleBuffer: CMSampleBuffer,
                       from connection: AVCaptureConnection) {
        count += 1
        guard jpeg == nil, let buf = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
        received = String(CVPixelBufferGetWidth(buf)) + "x" + String(CVPixelBufferGetHeight(buf))
        let now = ProcessInfo.processInfo.systemUptime
        if first == nil { first = now }
        guard now - (first ?? now) >= 1.0, CVPixelBufferGetWidth(buf) == w, CVPixelBufferGetHeight(buf) == h else { return }
        let context = CIContext()
        jpeg = context.jpegRepresentation(of: CIImage(cvPixelBuffer: buf),
            colorSpace: CGColorSpaceCreateDeviceRGB(), options: [kCGImageDestinationLossyCompressionQuality as CIImageRepresentationOption: 0.97])
        ready.signal()
    }
}
do {
    let session = AVCaptureSession()
    let input = try AVCaptureDeviceInput(device: camera)
    let output = AVCaptureVideoDataOutput()
    let frames = Frame(width: w, height: h)
    session.beginConfiguration()
    guard session.canAddInput(input) else { fail("CAMERA_BUSY") }
    session.addInput(input)
    output.alwaysDiscardsLateVideoFrames = true
    output.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA]
    output.setSampleBufferDelegate(frames, queue: DispatchQueue(label: "hardware.still"))
    guard session.canAddOutput(output) else { fail("CAMERA_OUTPUT_FAILED") }
    session.addOutput(output)
    session.commitConfiguration()
    try camera.lockForConfiguration()
    camera.activeFormat = format
    if camera.isExposureModeSupported(.continuousAutoExposure) { camera.exposureMode = .continuousAutoExposure }
    camera.unlockForConfiguration()
    session.startRunning()
    let result = frames.ready.wait(timeout: .now()+7)
    session.stopRunning()
    guard result == .success, let data = frames.jpeg else { fail("NO_FRAME: " + frames.received + " frames=" + String(frames.count)) }
    FileHandle.standardOutput.write(data)
} catch { fail("CAMERA_UNAVAILABLE") }
