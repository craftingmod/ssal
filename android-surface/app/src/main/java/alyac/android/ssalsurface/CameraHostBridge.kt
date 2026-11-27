package alyac.android.ssalsurface

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.hardware.camera2.CameraAccessException
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.ImageReader
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.os.Handler
import android.os.HandlerThread
import android.os.ParcelFileDescriptor
import android.system.Os
import android.system.OsConstants
import android.util.Log
import java.io.DataInputStream
import java.io.File
import java.io.FileDescriptor
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong

internal class CameraHostBridge(private val context: Context) {
    private val lock = Any()
    private val sessionOpLock = Any()
    private val path by lazy { File(context.cacheDir, "ssal-camera.sock") }
    private var serverSocket: LocalSocket? = null
    private var activePeer: LocalSocket? = null
    private var running = false

    private var ringPfd: ParcelFileDescriptor? = null
    private var ringAddr: Long = 0L
    private var nextSlot = 0
    private val frameSeq = AtomicLong(0L)

    private var cameraThread: HandlerThread? = null
    private var cameraHandler: Handler? = null
    private var cameraDevice: CameraDevice? = null
    private var captureSession: CameraCaptureSession? = null
    private var imageReader: ImageReader? = null
    private var openVirtualId: Int = -1
    private var desiredVirtualId: Int = -1
    private var desiredWidth: Int = 0
    private var desiredHeight: Int = 0
    private var availabilityCallback: CameraManager.AvailabilityCallback? = null
    private var reopenExecutor: ExecutorService? = null

    private val hostIds = arrayOfNulls<String>(2)
    private val hostOrientations = intArrayOf(90, 270)

    fun start() {
        synchronized(lock) {
            if (running) return
            discoverCameras()
            val fd = nativeCreateRingMemfd(RING_BYTES)
            if (fd < 0) {
                Log.w(TAG, "Failed to create camera ring memfd")
                return
            }
            val pfd = ParcelFileDescriptor.adoptFd(fd)
            val addr = nativeMapRing(pfd.fd, RING_BYTES)
            if (addr == 0L) {
                runCatching { pfd.close() }
                Log.w(TAG, "Failed to mmap camera ring memfd")
                return
            }
            ringPfd = pfd
            ringAddr = addr

            val sock = LocalSocket()
            val listener = try {
                path.delete()
                sock.bind(LocalSocketAddress(path.absolutePath, LocalSocketAddress.Namespace.FILESYSTEM))
                Os.chmod(path.absolutePath, 0x180)
                LocalServerSocket(sock.fileDescriptor)
            } catch (e: Exception) {
                Log.w(TAG, "Cannot open camera bridge socket", e)
                runCatching { sock.close() }
                path.delete()
                releaseRing()
                return
            }

            serverSocket = sock
            running = true
            cameraThread = HandlerThread("SsalCamCamera2").apply {
                start()
                cameraHandler = Handler(looper)
            }
            val executor = Executors.newSingleThreadExecutor { r -> Thread(r, "SsalCamReopen") }
            reopenExecutor = executor
            val manager = context.getSystemService(CameraManager::class.java)
            val cb = object : CameraManager.AvailabilityCallback() {
                override fun onCameraAvailable(cameraId: String) {
                    val targetVirtualId = synchronized(lock) {
                        if (running && activePeer != null && cameraDevice == null &&
                            desiredVirtualId in 0..1 && hostIds[desiredVirtualId] == cameraId
                        ) {
                            desiredVirtualId
                        } else {
                            -1
                        }
                    }
                    if (targetVirtualId >= 0) {
                        runCatching { executor.execute { tryReacquireCamera(targetVirtualId) } }
                    }
                }
            }
            availabilityCallback = cb
            runCatching { manager?.registerAvailabilityCallback(cb, cameraHandler) }
            Thread({ acceptLoop(sock, listener) }, "SsalCamBridge").start()
        }
    }

    fun stop() {
        val cb: CameraManager.AvailabilityCallback?
        val executor: ExecutorService?
        synchronized(lock) {
            running = false
            activePeer?.let { runCatching { it.shutdownInput(); it.shutdownOutput(); it.close() } }
            activePeer = null
            serverSocket?.let {
                runCatching { Os.shutdown(it.fileDescriptor, OsConstants.SHUT_RDWR) }
                runCatching { it.close() }
            }
            serverSocket = null
            path.delete()
            desiredVirtualId = -1
            desiredWidth = 0
            desiredHeight = 0
            closeCameraLocked()
            cb = availabilityCallback
            availabilityCallback = null
            executor = reopenExecutor
            reopenExecutor = null
            cameraThread?.quitSafely()
            cameraThread = null
            cameraHandler = null
            releaseRing()
        }
        if (cb != null) {
            runCatching {
                context.getSystemService(CameraManager::class.java)?.unregisterAvailabilityCallback(cb)
            }
        }
        executor?.shutdownNow()
    }

    private fun releaseRing() {
        if (ringAddr != 0L) {
            nativeUnmapRing(ringAddr, RING_BYTES)
            ringAddr = 0L
        }
        ringPfd?.let { runCatching { it.close() } }
        ringPfd = null
    }

    private fun discoverCameras() {
        val manager = context.getSystemService(CameraManager::class.java) ?: return
        runCatching {
            for (id in manager.cameraIdList) {
                val chars = manager.getCameraCharacteristics(id)
                val facing = chars.get(CameraCharacteristics.LENS_FACING) ?: continue
                val orient = chars.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90
                if (facing == CameraCharacteristics.LENS_FACING_BACK && hostIds[0] == null) {
                    hostIds[0] = id
                    hostOrientations[0] = orient
                } else if (facing == CameraCharacteristics.LENS_FACING_FRONT && hostIds[1] == null) {
                    hostIds[1] = id
                    hostOrientations[1] = orient
                }
            }
        }
    }

    private fun acceptLoop(sock: LocalSocket, listener: LocalServerSocket) {
        while (synchronized(lock) { running && serverSocket === sock }) {
            val peer = try {
                listener.accept()
            } catch (_: IOException) {
                return
            }
            peer.use {
                try {
                    val creds = peer.peerCredentials
                    if (creds.uid != 0 || creds.pid <= 0) return@use
                    synchronized(lock) {
                        if (!running || serverSocket !== sock) return@use
                        activePeer = peer
                    }
                    servePeer(sock, peer)
                } catch (_: IOException) {
                } finally {
                    synchronized(lock) {
                        if (activePeer === peer) activePeer = null
                        desiredVirtualId = -1
                        desiredWidth = 0
                        desiredHeight = 0
                        closeCameraLocked()
                    }
                }
            }
        }
    }

    private fun servePeer(sock: LocalSocket, peer: LocalSocket) {
        val pfd = synchronized(lock) { ringPfd } ?: return
        sendHello(peer, pfd.fileDescriptor)
        val input = DataInputStream(peer.inputStream)
        val hdr = ByteArray(5)
        while (synchronized(lock) { running && serverSocket === sock }) {
            input.readFully(hdr)
            val len = ByteBuffer.wrap(hdr, 0, 4).order(ByteOrder.LITTLE_ENDIAN).int
            val msgType = hdr[4].toInt() and 0xFF
            if (len < 0 || len > 65536) break
            val payload = ByteArray(len)
            if (len > 0) input.readFully(payload)
            try {
                handleMessage(peer, msgType, payload)
            } catch (e: Exception) {
                Log.w(TAG, "handleMessage failed type=$msgType", e)
            }
        }
    }

    private fun sendHello(peer: LocalSocket, memfd: FileDescriptor) {
        val buf = ByteBuffer.allocate(18).order(ByteOrder.LITTLE_ENDIAN)
        buf.putInt(SLOT_COUNT)
        buf.putInt(SLOT_BYTES)
        buf.putInt(hostOrientations[0])
        buf.putInt(hostOrientations[1])
        buf.put(if (hostIds[0] != null) 1.toByte() else 0.toByte())
        buf.put(if (hostIds[1] != null) 1.toByte() else 0.toByte())
        peer.setFileDescriptorsForSend(arrayOf(memfd))
        sendPacket(peer, MSG_HELLO, buf.array())
    }

    private fun sendStatus(peer: LocalSocket, reqType: Int, status: Int) {
        sendPacket(peer, MSG_STATUS, byteArrayOf(reqType.toByte(), status.toByte()))
    }

    private fun sendPacket(peer: LocalSocket, msgType: Int, payload: ByteArray) {
        val pkt = ByteBuffer.allocate(5 + payload.size).order(ByteOrder.LITTLE_ENDIAN)
        pkt.putInt(payload.size)
        pkt.put(msgType.toByte())
        pkt.put(payload)
        synchronized(peer) {
            peer.outputStream.write(pkt.array())
            peer.outputStream.flush()
        }
    }

    private fun handleMessage(peer: LocalSocket, msgType: Int, payload: ByteArray) {
        val bb = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        when (msgType) {
            MSG_OPEN -> {
                if (payload.size < 4) return
                val camId = bb.int
                val status = openHostCamera(camId)
                sendStatus(peer, MSG_OPEN, status)
            }
            MSG_CLOSE -> {
                if (payload.size < 4) return
                val camId = bb.int
                synchronized(sessionOpLock) {
                    synchronized(lock) {
                        if (openVirtualId == camId || desiredVirtualId == camId) {
                            desiredVirtualId = -1
                            desiredWidth = 0
                            desiredHeight = 0
                            closeCameraLocked()
                        }
                    }
                }
                sendStatus(peer, MSG_CLOSE, STATUS_OK)
            }
            MSG_CONFIGURE -> {
                if (payload.size < 16) return
                val camId = bb.int
                val width = bb.int.coerceIn(160, 1920)
                val height = bb.int.coerceIn(120, 1080)
                val status = configureSession(camId, width, height)
                sendStatus(peer, MSG_CONFIGURE, status)
            }
            MSG_SET_CONTROL -> {
                // Torch/zoom updates can be applied to repeating request if active.
            }
        }
    }

    private fun canUseCamera(): Boolean =
        context.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED

    private fun openHostCamera(virtualId: Int): Int =
        synchronized(sessionOpLock) { openHostCameraLocked(virtualId, isReacquire = false) }

    @SuppressLint("MissingPermission")
    private fun openHostCameraLocked(virtualId: Int, isReacquire: Boolean): Int {
        if (!canUseCamera()) return STATUS_DISABLED
        if (virtualId !in 0..1) return STATUS_DISCONNECTED
        val realId = hostIds[virtualId] ?: return STATUS_DISCONNECTED
        val manager = context.getSystemService(CameraManager::class.java) ?: return STATUS_ERROR
        val handler = synchronized(lock) { cameraHandler } ?: return STATUS_ERROR

        synchronized(lock) {
            if (isReacquire) {
                if (!running || activePeer == null || cameraDevice != null || desiredVirtualId != virtualId) {
                    return STATUS_OK
                }
            } else {
                if (desiredVirtualId != virtualId) {
                    desiredWidth = 0
                    desiredHeight = 0
                }
                desiredVirtualId = virtualId
            }
            closeCameraLocked()
        }

        val latch = CountDownLatch(1)
        var resultStatus = STATUS_ERROR
        var openAborted = false

        try {
            manager.openCamera(
                realId,
                object : CameraDevice.StateCallback() {
                    override fun onOpened(camera: CameraDevice) {
                        var closeExtra = false
                        synchronized(lock) {
                            if (!running || activePeer == null || openAborted || desiredVirtualId != virtualId) {
                                closeExtra = true
                                resultStatus = STATUS_DISCONNECTED
                            } else {
                                cameraDevice = camera
                                openVirtualId = virtualId
                                resultStatus = STATUS_OK
                            }
                        }
                        if (closeExtra) {
                            runCatching { camera.close() }
                        }
                        latch.countDown()
                    }

                    override fun onDisconnected(camera: CameraDevice) {
                        var wasActive = false
                        synchronized(lock) {
                            openAborted = true
                            if (cameraDevice === camera) {
                                wasActive = true
                                closeCameraLocked()
                            } else {
                                runCatching { camera.close() }
                            }
                            if (latch.count > 0) {
                                resultStatus = STATUS_DISCONNECTED
                            }
                        }
                        latch.countDown()
                        Log.i(TAG, "Host camera $virtualId disconnected (evicted)")
                        if (wasActive || !isReacquire) {
                            notifyDeviceState(virtualId, STATUS_DISCONNECTED)
                        }
                    }

                    override fun onError(camera: CameraDevice, error: Int) {
                        val mapped = mapCameraError(error)
                        var wasActive = false
                        synchronized(lock) {
                            openAborted = true
                            if (cameraDevice === camera) {
                                wasActive = true
                                closeCameraLocked()
                            } else {
                                runCatching { camera.close() }
                            }
                            if (latch.count > 0) {
                                resultStatus = mapped
                            }
                        }
                        latch.countDown()
                        Log.w(TAG, "Host camera $virtualId error=$error mapped=$mapped")
                        if (wasActive || !isReacquire) {
                            notifyDeviceState(virtualId, mapped)
                        }
                    }
                },
                handler,
            )
        } catch (e: CameraAccessException) {
            val mapped = mapAccessException(e.reason)
            if (!isReacquire) {
                synchronized(lock) {
                    if (desiredVirtualId == virtualId) {
                        desiredVirtualId = -1
                        desiredWidth = 0
                        desiredHeight = 0
                    }
                }
            }
            return mapped
        } catch (_: SecurityException) {
            if (!isReacquire) {
                synchronized(lock) {
                    if (desiredVirtualId == virtualId) {
                        desiredVirtualId = -1
                        desiredWidth = 0
                        desiredHeight = 0
                    }
                }
            }
            return STATUS_DISABLED
        }

        val completed = latch.await(3, TimeUnit.SECONDS)
        if (!completed) {
            synchronized(lock) {
                if (cameraDevice == null) {
                    openAborted = true
                    resultStatus = STATUS_ERROR
                }
            }
        }
        if (resultStatus == STATUS_OK) {
            notifyDeviceState(virtualId, STATUS_OK)
        } else if (!isReacquire) {
            synchronized(lock) {
                if (desiredVirtualId == virtualId) {
                    desiredVirtualId = -1
                    desiredWidth = 0
                    desiredHeight = 0
                }
            }
        }
        return resultStatus
    }

    private fun configureSession(virtualId: Int, width: Int, height: Int): Int =
        synchronized(sessionOpLock) { configureSessionLocked(virtualId, width, height) }

    private fun configureSessionLocked(virtualId: Int, width: Int, height: Int): Int {
        val device: CameraDevice
        val handler: Handler
        synchronized(lock) {
            val dev = cameraDevice
            if (dev == null || openVirtualId != virtualId) {
                return STATUS_DISCONNECTED
            }
            device = dev
            handler = cameraHandler ?: return STATUS_ERROR
            desiredVirtualId = virtualId
            desiredWidth = width
            desiredHeight = height
            runCatching { captureSession?.close() }
            captureSession = null
            runCatching { imageReader?.close() }
            imageReader = null
        }

        val reader = ImageReader.newInstance(width, height, ImageFormat.YUV_420_888, 3)
        reader.setOnImageAvailableListener({ r ->
            var payloadToSend: ByteArray? = null
            var peerToSend: LocalSocket? = null
            try {
                synchronized(lock) {
                    if (imageReader !== r) return@setOnImageAvailableListener
                    val peer = activePeer ?: return@setOnImageAvailableListener
                    val addr = ringAddr
                    if (addr == 0L) return@setOnImageAvailableListener
                    val image = r.acquireLatestImage() ?: return@setOnImageAvailableListener
                    try {
                        payloadToSend = copyImageToRingLocked(virtualId, addr, image)
                        if (payloadToSend != null) peerToSend = peer
                    } finally {
                        runCatching { image.close() }
                    }
                }
            } catch (_: IllegalStateException) {
                return@setOnImageAvailableListener
            } catch (_: Exception) {
                return@setOnImageAvailableListener
            }
            val payload = payloadToSend
            val peer = peerToSend
            if (payload != null && peer != null) {
                runCatching { sendPacket(peer, MSG_FRAME_READY, payload) }
            }
        }, handler)

        val latch = CountDownLatch(1)
        var status = STATUS_ERROR
        try {
            @Suppress("DEPRECATION")
            device.createCaptureSession(
                listOf(reader.surface),
                object : CameraCaptureSession.StateCallback() {
                    override fun onConfigured(session: CameraCaptureSession) {
                        var closeStale = false
                        synchronized(lock) {
                            if (!running || cameraDevice !== device || openVirtualId != virtualId) {
                                closeStale = true
                            } else {
                                captureSession = session
                                imageReader = reader
                            }
                        }
                        if (closeStale) {
                            runCatching { session.close() }
                            status = STATUS_DISCONNECTED
                            latch.countDown()
                            return
                        }
                        try {
                            val req = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                                addTarget(reader.surface)
                                set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO)
                            }
                            session.setRepeatingRequest(req.build(), null, handler)
                            status = STATUS_OK
                        } catch (e: Exception) {
                            synchronized(lock) {
                                if (captureSession === session) captureSession = null
                                if (imageReader === reader) imageReader = null
                            }
                            status = if (e is IllegalStateException) STATUS_DISCONNECTED else STATUS_ERROR
                        }
                        latch.countDown()
                    }

                    override fun onConfigureFailed(session: CameraCaptureSession) {
                        status = STATUS_ERROR
                        latch.countDown()
                    }
                },
                handler,
            )
        } catch (e: CameraAccessException) {
            if (e.reason == CameraAccessException.CAMERA_DISCONNECTED) {
                synchronized(lock) {
                    if (cameraDevice === device) closeCameraLocked()
                }
            }
            runCatching { reader.close() }
            return mapAccessException(e.reason)
        } catch (_: IllegalStateException) {
            synchronized(lock) {
                if (cameraDevice === device) closeCameraLocked()
            }
            runCatching { reader.close() }
            return STATUS_DISCONNECTED
        } catch (_: Exception) {
            runCatching { reader.close() }
            return STATUS_ERROR
        }
        latch.await(3, TimeUnit.SECONDS)
        if (status != STATUS_OK) {
            synchronized(lock) {
                if (imageReader === reader) imageReader = null
            }
            runCatching { reader.close() }
        }
        return status
    }

    private fun tryReacquireCamera(virtualId: Int) {
        synchronized(sessionOpLock) {
            val (w, h) = synchronized(lock) {
                if (!running || activePeer == null || cameraDevice != null || desiredVirtualId != virtualId) {
                    return
                }
                desiredWidth to desiredHeight
            }
            val openStatus = openHostCameraLocked(virtualId, isReacquire = true)
            if (openStatus == STATUS_OK && w > 0 && h > 0) {
                configureSessionLocked(virtualId, w, h)
            }
        }
    }

    private fun copyImageToRingLocked(
        virtualId: Int,
        addr: Long,
        image: android.media.Image,
    ): ByteArray? {
        val w = image.width
        val h = image.height
        val need = w * h * 3 / 2
        if (need > SLOT_BYTES) return null
        val planes = image.planes
        if (planes.size < 3) return null

        val slotIdx = nextSlot
        nextSlot = (nextSlot + 1) % SLOT_COUNT

        val ok = nativeWriteI420Slot(
            addr,
            slotIdx * SLOT_BYTES,
            planes[0].buffer, planes[0].rowStride,
            planes[1].buffer, planes[1].rowStride, planes[1].pixelStride,
            planes[2].buffer, planes[2].rowStride, planes[2].pixelStride,
            w, h,
        )
        if (!ok) return null

        val seq = frameSeq.incrementAndGet()
        val payload = ByteBuffer.allocate(32).order(ByteOrder.LITTLE_ENDIAN)
        payload.putInt(virtualId)
        payload.putInt(slotIdx)
        payload.putInt(w)
        payload.putInt(h)
        payload.putLong(image.timestamp)
        payload.putLong(seq)
        return payload.array()
    }

    private fun notifyDeviceState(virtualId: Int, status: Int) {
        val peer = synchronized(lock) { activePeer } ?: return
        val payload = ByteBuffer.allocate(5).order(ByteOrder.LITTLE_ENDIAN)
        payload.putInt(virtualId)
        payload.put(status.toByte())
        runCatching { sendPacket(peer, MSG_DEVICE_STATE, payload.array()) }
    }

    private fun closeCameraLocked() {
        runCatching { captureSession?.close() }
        captureSession = null
        runCatching { cameraDevice?.close() }
        cameraDevice = null
        runCatching { imageReader?.close() }
        imageReader = null
        openVirtualId = -1
    }

    private fun mapAccessException(reason: Int) = when (reason) {
        CameraAccessException.CAMERA_IN_USE,
        CameraAccessException.MAX_CAMERAS_IN_USE -> STATUS_IN_USE
        CameraAccessException.CAMERA_DISABLED -> STATUS_DISABLED
        CameraAccessException.CAMERA_DISCONNECTED -> STATUS_DISCONNECTED
        else -> STATUS_ERROR
    }

    private fun mapCameraError(error: Int) = when (error) {
        CameraDevice.StateCallback.ERROR_CAMERA_IN_USE,
        CameraDevice.StateCallback.ERROR_MAX_CAMERAS_IN_USE -> STATUS_IN_USE
        CameraDevice.StateCallback.ERROR_CAMERA_DISABLED -> STATUS_DISABLED
        CameraDevice.StateCallback.ERROR_CAMERA_DEVICE,
        CameraDevice.StateCallback.ERROR_CAMERA_SERVICE -> STATUS_DISCONNECTED
        else -> STATUS_ERROR
    }

    private external fun nativeCreateRingMemfd(sizeBytes: Int): Int
    private external fun nativeMapRing(fd: Int, sizeBytes: Int): Long
    private external fun nativeUnmapRing(addr: Long, sizeBytes: Int)
    private external fun nativeWriteI420Slot(
        addr: Long, slotOffset: Int,
        yBuf: ByteBuffer, yRowStride: Int,
        uBuf: ByteBuffer, uRowStride: Int, uPixelStride: Int,
        vBuf: ByteBuffer, vRowStride: Int, vPixelStride: Int,
        width: Int, height: Int,
    ): Boolean

    companion object {
        private const val TAG = "SsalCamBridge"
        private const val SLOT_COUNT = 4
        private const val SLOT_BYTES = 4 * 1024 * 1024
        private const val RING_BYTES = SLOT_COUNT * SLOT_BYTES

        private const val MSG_HELLO = 0x01
        private const val MSG_OPEN = 0x02
        private const val MSG_CLOSE = 0x03
        private const val MSG_CONFIGURE = 0x04
        private const val MSG_SET_CONTROL = 0x05

        private const val MSG_STATUS = 0x81
        private const val MSG_FRAME_READY = 0x82
        private const val MSG_DEVICE_STATE = 0x83

        private const val STATUS_OK = 0
        private const val STATUS_IN_USE = 1
        private const val STATUS_DISABLED = 2
        private const val STATUS_DISCONNECTED = 3
        private const val STATUS_ERROR = 4
    }
}
