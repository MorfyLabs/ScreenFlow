using Android.Content;
using Android.Graphics;
using Android.Hardware.Camera2;
using Android.Hardware.Display;
using Android.Media.Projection;
using Android.Opengl;
using Android.OS;
using Android.Runtime;
using Android.Util;
using Log = ScreenFlow.Core.Diagnostics.Log;
using Android.Views;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Infrastructure.Media;
using Handler = Android.OS.Handler;

namespace ScreenFlow.Phone;

internal static class Screens
{
    public static Display Default(Context context) => ((DisplayManager)context.GetSystemService(Context.DisplayService)!).GetDisplay(Display.DefaultDisplay)!;

    public static (int Width, int Height, int Dpi) Metrics(Context context)
    {
        var metrics = new DisplayMetrics();
#pragma warning disable CA1422
        Default(context).GetRealMetrics(metrics);
#pragma warning restore CA1422
        return (metrics.WidthPixels, metrics.HeightPixels, (int)metrics.DensityDpi);
    }
}

/// <summary>A tela do celular (MediaProjection). A permissão vale uma captura: o mesmo VirtualDisplay é redimensionado.</summary>
public sealed class ScreenSource : IVideoSource
{
    private readonly Context _context;
    private readonly MediaProjection _projection;
    private readonly ProjectionCallback _callback;
    private readonly object _gate = new();
    private VirtualDisplay? _display;
    private SurfaceEncoder? _current;
    private volatile bool _lost;

    public ScreenSource(Context context, MediaProjection projection)
    {
        _context = context.ApplicationContext!;
        _projection = projection;
        _callback = new ProjectionCallback(() => _lost = true);
        projection.RegisterCallback(_callback, new Handler(Looper.MainLooper!));
    }

    public MediaProjection Projection => _projection;
    public string Description => "Tela do celular";
    public bool Lost => _lost;
    public (int Width, int Height) Size { get { var m = Screens.Metrics(_context); return (m.Width, m.Height); } }

    public IVideoEncoding Open(EncoderSettings settings, Action<EncodedPacket> onPacket)
    {
        lock (_gate)
        {
            if (_lost) throw new InvalidOperationException("O Android encerrou a captura da tela.");
            var encoder = new SurfaceEncoder(settings, onPacket, Detach);
            var dpi = Screens.Metrics(_context).Dpi;
            try
            {
                if (_display is null)
                    _display = _projection.CreateVirtualDisplay("ScreenFlow", settings.Width, settings.Height, dpi, (DisplayFlags)16 /* AUTO_MIRROR */, encoder.Input, null, null)
                        ?? throw new InvalidOperationException("O Android não liberou a captura da tela.");
                else
                {
                    _display.Resize(settings.Width, settings.Height, dpi);
                    _display.Surface = encoder.Input;
                }
            }
            catch { encoder.Dispose(); throw; }
            _current = encoder;
            return encoder;
        }
    }

    private void Detach(SurfaceEncoder encoder)
    {
        lock (_gate)
        {
            if (_current != encoder) return;
            _current = null;
            if (_display is not null) _display.Surface = null;
        }
    }

    public void Dispose()
    {
        lock (_gate)
        {
            _display?.Release();
            _display = null;
            _projection.UnregisterCallback(_callback);
            _projection.Stop();
        }
    }

    private sealed class ProjectionCallback(Action stopped) : MediaProjection.Callback
    {
        public override void OnStop() => stopped();
    }
}

/// <summary>Onde a prévia da câmera aparece (a tela de transmitir).</summary>
public static class CameraPreview
{
    public static volatile Surface? Surface;
    public static volatile int Width, Height;
}

/// <summary>
/// A câmera frontal ou traseira. Os quadros passam por OpenGL para saírem em pé com o celular em qualquer posição e para a
/// prévia usar a mesma captura.
/// </summary>
public sealed class CameraSource : IVideoSource
{
    private readonly Context _context;
    private readonly bool _front;
    private volatile bool _lost;
    private Relay? _relay;

    public CameraSource(Context context, bool front) { _context = context.ApplicationContext!; _front = front; }

    public string Description => _front ? "Câmera frontal" : "Câmera traseira";
    public bool Lost => _lost;
    private int Rotation => (int)Screens.Default(_context).Rotation;
    public (int Width, int Height) Size => Rotation is 1 or 3 ? (1280, 720) : (720, 1280);

    public IVideoEncoding Open(EncoderSettings settings, Action<EncodedPacket> onPacket)
    {
        _relay?.Dispose();
        var encoder = new SurfaceEncoder(settings, onPacket, _ => { _relay?.Dispose(); _relay = null; });
        try { _relay = new Relay(_context, _front, encoder.Input, settings, Rotation, () => _lost = true); }
        catch { encoder.Dispose(); throw; }
        return encoder;
    }

    public void Dispose()
    {
        _relay?.Dispose();
        _relay = null;
    }

    private sealed class Relay : Java.Lang.Object, SurfaceTexture.IOnFrameAvailableListener, IDisposable
    {
        private const string Vertex = "attribute vec4 p; attribute vec4 t; uniform mat4 m; varying vec2 v; void main(){ gl_Position=p; v=(m*t).xy; }";
        private const string Fragment = "#extension GL_OES_EGL_image_external : require\nprecision mediump float; varying vec2 v; uniform samplerExternalOES s; void main(){ gl_FragColor=texture2D(s,v); }";
        private readonly HandlerThread _thread = new("ScreenFlow camera");
        private readonly Handler _handler;
        private readonly float[] _matrix = new float[16];
        private readonly int _width, _height, _rotation;
        private EGLDisplay _egl = null!;
        private EGLContext _eglContext = null!;
        private EGLConfig _config = null!;
        private EGLSurface _encoderSurface = null!;
        private EGLSurface? _previewSurface;
        private Surface? _previewFor;
        private SurfaceTexture _texture = null!;
        private Surface _cameraSurface = null!;
        private CameraDevice? _camera;
        private CameraCaptureSession? _session;
        private int _program, _textureId;
        private Java.Nio.FloatBuffer _quad = null!, _uv = null!;
        private bool _disposed;

        public Relay(Context context, bool front, Surface output, EncoderSettings settings, int rotation, Action lost)
        {
            (_width, _height, _rotation) = (settings.Width, settings.Height, rotation);
            _thread.Start();
            _handler = new Handler(_thread.Looper!);
            var ready = new TaskCompletionSource();
            _handler.Post(() =>
            {
                try
                {
                    SetUp(output);
                    OpenCamera(context, front, settings.Fps, ready, lost);
                }
                catch (Exception exception) { ready.TrySetException(exception); }
            });
            if (!ready.Task.Wait(TimeSpan.FromSeconds(5))) { Dispose(); throw new InvalidOperationException("A câmera não respondeu."); }
            if (ready.Task.IsFaulted) { Dispose(); throw ready.Task.Exception!.InnerException!; }
        }

        private void SetUp(Surface output)
        {
            _egl = EGL14.EglGetDisplay(EGL14.EglDefaultDisplay)!;
            var version = new int[2];
            EGL14.EglInitialize(_egl, version, 0, version, 1);
            var configs = new EGLConfig[1];
            var count = new int[1];
            EGL14.EglChooseConfig(_egl, [EGL14.EglRedSize, 8, EGL14.EglGreenSize, 8, EGL14.EglBlueSize, 8, EGL14.EglRenderableType, EGL14.EglOpenglEs2Bit, 0x3142 /* RECORDABLE */, 1, EGL14.EglNone], 0, configs, 0, 1, count, 0);
            _config = configs[0];
            _eglContext = EGL14.EglCreateContext(_egl, _config, EGL14.EglNoContext, [EGL14.EglContextClientVersion, 2, EGL14.EglNone], 0)!;
            _encoderSurface = EGL14.EglCreateWindowSurface(_egl, _config, output, [EGL14.EglNone], 0)!;
            EGL14.EglMakeCurrent(_egl, _encoderSurface, _encoderSurface, _eglContext);
            _program = GLES20.GlCreateProgram();
            foreach (var (type, source) in new[] { (GLES20.GlVertexShader, Vertex), (GLES20.GlFragmentShader, Fragment) })
            {
                var shader = GLES20.GlCreateShader(type);
                GLES20.GlShaderSource(shader, source);
                GLES20.GlCompileShader(shader);
                GLES20.GlAttachShader(_program, shader);
            }
            GLES20.GlLinkProgram(_program);
            var ids = new int[1];
            GLES20.GlGenTextures(1, ids, 0);
            _textureId = ids[0];
            GLES20.GlBindTexture(GLES11Ext.GlTextureExternalOes, _textureId);
            GLES20.GlTexParameteri(GLES11Ext.GlTextureExternalOes, GLES20.GlTextureMinFilter, GLES20.GlLinear);
            _quad = Buffer(Rotate([-1, -1, 1, -1, -1, 1, 1, 1], _rotation * 90));
            _uv = Buffer([0, 0, 1, 0, 0, 1, 1, 1]);
            _texture = new SurfaceTexture(_textureId);
            _texture.SetDefaultBufferSize(1280, 720);
            _texture.SetOnFrameAvailableListener(this, _handler);
            _cameraSurface = new Surface(_texture);
        }

        private static float[] Rotate(float[] points, int degrees)
        {
            var (sin, cos) = ((float)Math.Sin(degrees * Math.PI / 180), (float)Math.Cos(degrees * Math.PI / 180));
            for (var i = 0; i < points.Length; i += 2) (points[i], points[i + 1]) = (points[i] * cos - points[i + 1] * sin, points[i] * sin + points[i + 1] * cos);
            return points;
        }

        private static Java.Nio.FloatBuffer Buffer(float[] values)
        {
            var buffer = Java.Nio.ByteBuffer.AllocateDirect(values.Length * 4)!.Order(Java.Nio.ByteOrder.NativeOrder()!)!.AsFloatBuffer()!;
            buffer.Put(values);
            buffer.Position(0);
            return buffer;
        }

        private void OpenCamera(Context context, bool front, int fps, TaskCompletionSource ready, Action lost)
        {
            var manager = (CameraManager)context.GetSystemService(Context.CameraService)!;
            var wanted = front ? (int)LensFacing.Front : (int)LensFacing.Back;
            var id = manager.GetCameraIdList().FirstOrDefault(c => ((Java.Lang.Integer?)manager.GetCameraCharacteristics(c).Get(CameraCharacteristics.LensFacing!))?.IntValue() == wanted)
                ?? manager.GetCameraIdList().FirstOrDefault() ?? throw new InvalidOperationException("Este aparelho não tem câmera.");
            manager.OpenCamera(id, new DeviceCallback(camera =>
            {
                _camera = camera;
#pragma warning disable CA1422
                camera.CreateCaptureSession([_cameraSurface], new SessionCallback(session =>
                {
                    _session = session;
                    var request = camera.CreateCaptureRequest(CameraTemplate.Record)!;
                    request.AddTarget(_cameraSurface);
                    session.SetRepeatingRequest(request.Build()!, null, _handler);
                    ready.TrySetResult();
                }, () => ready.TrySetException(new InvalidOperationException("A câmera recusou a configuração."))), _handler);
#pragma warning restore CA1422
            }, () => { lost(); ready.TrySetException(new InvalidOperationException("A câmera está em uso ou foi desligada.")); }), _handler);
        }

        public void OnFrameAvailable(SurfaceTexture? texture)
        {
            if (_disposed) return;
            try
            {
                EGL14.EglMakeCurrent(_egl, _encoderSurface, _encoderSurface, _eglContext);
                _texture.UpdateTexImage();
                _texture.GetTransformMatrix(_matrix);
                Draw(_width, _height);
                EGLExt.EglPresentationTimeANDROID(_egl, _encoderSurface, _texture.Timestamp);
                EGL14.EglSwapBuffers(_egl, _encoderSurface);
                var preview = CameraPreview.Surface;
                if (preview != _previewFor)
                {
                    if (_previewSurface is not null) EGL14.EglDestroySurface(_egl, _previewSurface);
                    _previewSurface = preview is { IsValid: true } ? EGL14.EglCreateWindowSurface(_egl, _config, preview, [EGL14.EglNone], 0) : null;
                    _previewFor = preview;
                }
                if (_previewSurface is null || _previewSurface == EGL14.EglNoSurface) return;
                EGL14.EglMakeCurrent(_egl, _previewSurface, _previewSurface, _eglContext);
                Draw(CameraPreview.Width, CameraPreview.Height);
                EGL14.EglSwapBuffers(_egl, _previewSurface);
            }
            catch (Java.Lang.Exception exception) { Log.Debug($"Quadro da câmera: {exception.Message}"); }
        }

        private void Draw(int width, int height)
        {
            GLES20.GlViewport(0, 0, width, height);
            GLES20.GlUseProgram(_program);
            var position = GLES20.GlGetAttribLocation(_program, "p");
            var coordinate = GLES20.GlGetAttribLocation(_program, "t");
            GLES20.GlEnableVertexAttribArray(position);
            GLES20.GlVertexAttribPointer(position, 2, GLES20.GlFloat, false, 0, _quad);
            GLES20.GlEnableVertexAttribArray(coordinate);
            GLES20.GlVertexAttribPointer(coordinate, 2, GLES20.GlFloat, false, 0, _uv);
            GLES20.GlUniformMatrix4fv(GLES20.GlGetUniformLocation(_program, "m"), 1, false, _matrix, 0);
            GLES20.GlDrawArrays(GLES20.GlTriangleStrip, 0, 4);
        }

        void IDisposable.Dispose() => Close();
        public new void Dispose() => Close();

        private void Close()
        {
            if (_disposed) return;
            _disposed = true;
            var done = new ManualResetEventSlim();
            _handler.Post(() =>
            {
                try
                {
                    _session?.Close();
                    _camera?.Close();
                    _texture?.Release();
                    _cameraSurface?.Release();
                    if (_egl is not null)
                    {
                        EGL14.EglMakeCurrent(_egl, EGL14.EglNoSurface, EGL14.EglNoSurface, EGL14.EglNoContext);
                        if (_previewSurface is not null) EGL14.EglDestroySurface(_egl, _previewSurface);
                        if (_encoderSurface is not null) EGL14.EglDestroySurface(_egl, _encoderSurface);
                        if (_eglContext is not null) EGL14.EglDestroyContext(_egl, _eglContext);
                    }
                }
                catch (Java.Lang.Exception exception) { Log.Debug($"Fim da câmera: {exception.Message}"); }
                finally { done.Set(); }
            });
            done.Wait(2000);
            _thread.QuitSafely();
        }
    }

    private sealed class DeviceCallback(Action<CameraDevice> opened, Action failed) : CameraDevice.StateCallback
    {
        public override void OnOpened(CameraDevice camera) => opened(camera);
        public override void OnDisconnected(CameraDevice camera) { camera.Close(); failed(); }
        public override void OnError(CameraDevice camera, [GeneratedEnum] CameraError error) { camera.Close(); failed(); }
    }

    private sealed class SessionCallback(Action<CameraCaptureSession> ready, Action failed) : CameraCaptureSession.StateCallback
    {
        public override void OnConfigured(CameraCaptureSession session) => ready(session);
        public override void OnConfigureFailed(CameraCaptureSession session) => failed();
    }
}
