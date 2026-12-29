@preconcurrency import CoreBluetooth
import Foundation
import RustCoreBridge
import os

/// CoreBluetooth BLE GATT adapter for the Anker Recording Bean (`D3200`) running on a dedicated serial queue with lazy TCC initialization and RPA UUID rotation assist.
public final class AnkerBeanBluetoothClient: NSObject, CBCentralManagerDelegate, CBPeripheralDelegate, @unchecked Sendable {
    public static let serviceUUID = CBUUID(string: "020CF5DA-0000-1000-8000-00805F9B34FB")
    public static let writeCharacteristicUUID = CBUUID(string: "00007777-0000-1000-8000-00805F9B34FB")
    public static let notifyCharacteristicUUID = CBUUID(string: "00008888-0000-1000-8000-00805F9B34FB")

    public let beanSession: VoxBeanSession
    public let enableHardwareBluetooth: Bool

    private let bleQueue = DispatchQueue(label: "com.voxflow.macos.ankerbean.ble", qos: .userInitiated)
    private let logger = Logger(subsystem: "com.voxflow.inputmethod.macos", category: "AnkerBeanBLE")
    private let centralInitializedFlag = OSAllocatedUnfairLock(initialState: false)

    private var central: CBCentralManager?
    private var activePeripheral: CBPeripheral?
    private var writeCharacteristic: CBCharacteristic?
    private var notifyCharacteristic: CBCharacteristic?
    private var discoveredPeripherals: [UUID: CBPeripheral] = [:]
    private var knownPeripheralsByMac: [Data: CBPeripheral] = [:]

    private var wantsActiveScan: Bool = false
    private var assistScanning: Bool = false
    private var isEstablished: Bool = false
    private var pendingOneClickPairAfterPowerOn: Bool = false
    private var pendingConnectRequest: (targetMac: [UInt8], peripheralHint: String?)?
    private var connectingTargetMac: [UInt8]?
    private var connectingPeripheralHint: String?
    private var lastReportedMaxWrite: Int = 20
    private var mtuPollGeneration: UInt64 = 0

    /// Optional callback fired after incoming BLE advertisements, GATT readiness, notifications, or disconnects mutate `VoxBeanSession`.
    public var onEvent: (@Sendable () -> Void)?

    public init(
        beanSession: VoxBeanSession,
        enableHardwareBluetooth: Bool = true
    ) {
        self.beanSession = beanSession
        self.enableHardwareBluetooth = enableHardwareBluetooth
        super.init()
    }

    /// True once `CBCentralManager` has been lazily created on `bleQueue`.
    public var isCentralManagerInitialized: Bool {
        centralInitializedFlag.withLock { $0 }
    }

    /// Lazily starts `CBCentralManager` only if `bean_pairing_v1.json` already exists on disk, avoiding unsolicited Bluetooth TCC prompts for users without an Anker Bean.
    public func activateIfPersistedPairingExists() {
        guard enableHardwareBluetooth, beanSession.hasPersistedBeanPairing else { return }
        bleQueue.async { [weak self] in
            guard let self else { return }
            self.ensureCentralManagerOnQueue()
            self.drainTransportCommandsOnQueue()
        }
    }

    /// Starts an 8-second one-click BLE pairing scan, instantiating `CBCentralManager` on first click.
    public func pairOneClick(at now: MonotonicMillis = .now()) {
        try? beanSession.pairOneClick(at: now)
        guard enableHardwareBluetooth else { return }
        bleQueue.async { [weak self] in
            guard let self else { return }
            let c = self.ensureCentralManagerOnQueue()
            if c?.state != .poweredOn {
                self.pendingOneClickPairAfterPowerOn = true
            }
            self.drainTransportCommandsOnQueue()
            self.onEvent?()
        }
    }

    /// Unpairs the stored `D3200`, deletes `bean_pairing_v1.json`, and drops any active BLE connection.
    public func unpair(at now: MonotonicMillis = .now()) {
        try? beanSession.unpair(at: now)
        guard enableHardwareBluetooth else { return }
        bleQueue.async { [weak self] in
            guard let self else { return }
            self.pendingOneClickPairAfterPowerOn = false
            self.pendingConnectRequest = nil
            self.drainTransportCommandsOnQueue()
            self.onEvent?()
        }
    }

    /// Toggles `HotMicStandby` (`0 ms` pre-roll audio streaming while connected and idle).
    public func setHotMicStandby(_ enabled: Bool, at now: MonotonicMillis = .now()) {
        try? beanSession.setHotMicStandby(enabled, at: now)
        guard enableHardwareBluetooth else { return }
        bleQueue.async { [weak self] in
            guard let self else { return }
            self.drainTransportCommandsOnQueue()
            self.onEvent?()
        }
    }

    /// Imports `d3200-auth.json` or `BeanBindingCredentials` JSON and drains queued auth frames.
    public func importCredentialsJSON(_ json: String, at now: MonotonicMillis = .now()) throws {
        try beanSession.importCredentialsJSON(json, at: now)
        guard enableHardwareBluetooth else { return }
        bleQueue.async { [weak self] in
            guard let self else { return }
            self.drainTransportCommandsOnQueue()
            self.onEvent?()
        }
    }

    /// Asynchronously drains all pending `BeanTransportCommand` items emitted by `VoxBeanSession`.
    public func drainTransportCommands() {
        guard enableHardwareBluetooth else { return }
        bleQueue.async { [weak self] in
            self?.drainTransportCommandsOnQueue()
        }
    }

    @discardableResult
    private func ensureCentralManagerOnQueue() -> CBCentralManager? {
        guard enableHardwareBluetooth else { return nil }
        if let central {
            return central
        }
        let created = CBCentralManager(delegate: self, queue: bleQueue)
        self.central = created
        centralInitializedFlag.withLock { $0 = true }
        return created
    }

    private func drainTransportCommandsOnQueue() {
        while let cmd = try? beanSession.pollTransportCommand() {
            executeTransportCommandOnQueue(cmd)
        }
    }

    private func executeTransportCommandOnQueue(_ command: BeanTransportCommand) {
        switch command {
        case .startScan:
            wantsActiveScan = true
            pendingConnectRequest = nil
            guard enableHardwareBluetooth else { return }
            let c: CBCentralManager?
            if let existing = central {
                c = existing
            } else if beanSession.hasPersistedBeanPairing || pendingOneClickPairAfterPowerOn {
                c = ensureCentralManagerOnQueue()
            } else {
                c = ensureCentralManagerOnQueue()
            }
            guard let c, c.state == .poweredOn else { return }
            startForegroundScanOnQueue(central: c)

        case .stopScan:
            wantsActiveScan = false
            if !assistScanning {
                central?.stopScan()
            }

        case let .connect(targetMac, peripheralHint):
            wantsActiveScan = false
            guard enableHardwareBluetooth else { return }
            let c = ensureCentralManagerOnQueue()
            guard let c else { return }
            if c.state != .poweredOn {
                pendingConnectRequest = (targetMac, peripheralHint)
                return
            }
            pendingConnectRequest = nil
            startConnectOnQueue(central: c, targetMac: targetMac, peripheralHint: peripheralHint)

        case .disconnect:
            wantsActiveScan = false
            pendingConnectRequest = nil
            stopAssistScanOnQueue()
            isEstablished = false
            connectingTargetMac = nil
            connectingPeripheralHint = nil
            mtuPollGeneration &+= 1
            if let p = activePeripheral {
                central?.cancelPeripheralConnection(p)
            }
            activePeripheral = nil
            writeCharacteristic = nil
            notifyCharacteristic = nil

        case let .writeGatt(payload):
            writeGattPayloadOnQueue(payload)
        }
    }

    private func startForegroundScanOnQueue(central: CBCentralManager) {
        let alreadyConnected = central.retrieveConnectedPeripherals(withServices: [Self.serviceUUID])
        for p in alreadyConnected {
            discoveredPeripherals[p.identifier] = p
            try? beanSession.onDiscovered(
                peripheralId: p.identifier.uuidString,
                localName: p.name,
                rssi: -35,
                serviceMatched: true,
                manufacturerData: Data(),
                at: .now()
            )
        }
        /* macOS CoreBluetooth service-filter blindness quirk: pass nil to scanForPeripherals in foreground so D3200 manufacturer advertisements are delivered reliably. */
        central.scanForPeripherals(
            withServices: nil,
            options: [CBCentralManagerScanOptionAllowDuplicatesKey: false]
        )
        drainTransportCommandsOnQueue()
    }

    private func startConnectOnQueue(
        central: CBCentralManager,
        targetMac: [UInt8],
        peripheralHint: String?
    ) {
        isEstablished = false
        writeCharacteristic = nil
        notifyCharacteristic = nil
        mtuPollGeneration &+= 1

        let hasRealMac = targetMac.count == 6 && targetMac.contains(where: { $0 != 0 })
        connectingTargetMac = hasRealMac ? targetMac : nil
        connectingPeripheralHint = peripheralHint

        let connectedList = central.retrieveConnectedPeripherals(withServices: [Self.serviceUUID])
        if let exactConnected = connectedList.first(where: { $0.identifier.uuidString == peripheralHint })
            ?? (peripheralHint == nil ? connectedList.first : nil)
            ?? (connectedList.count == 1 ? connectedList.first : nil)
        {
            discoveredPeripherals[exactConnected.identifier] = exactConnected
            activePeripheral = exactConnected
            exactConnected.delegate = self
            stopAssistScanOnQueue()
            if exactConnected.state == .connected {
                exactConnected.discoverServices(nil)
            } else {
                central.connect(exactConnected, options: nil)
            }
            return
        }

        var initialCandidate: CBPeripheral?
        if hasRealMac, let byMac = knownPeripheralsByMac[Data(targetMac)] {
            initialCandidate = byMac
        }
        if initialCandidate == nil,
           let hint = peripheralHint,
           let uuid = UUID(uuidString: hint)
        {
            initialCandidate = discoveredPeripherals[uuid]
                ?? central.retrievePeripherals(withIdentifiers: [uuid]).first
        }

        if let candidate = initialCandidate {
            discoveredPeripherals[candidate.identifier] = candidate
            activePeripheral = candidate
            candidate.delegate = self
            if candidate.state == .connected {
                stopAssistScanOnQueue()
                candidate.discoverServices(nil)
                return
            }
            central.connect(candidate, options: nil)
        }

        /* D3200 firmware 04.88 rotates BLE RPA peripheral UUIDs ~every 10 minutes; concurrent scanAssist matches mfr[0..6] == targetMac immediately when the stored CBPeripheral UUID is stale. */
        assistScanning = true
        central.scanForPeripherals(
            withServices: nil,
            options: [CBCentralManagerScanOptionAllowDuplicatesKey: false]
        )
    }

    private func stopAssistScanOnQueue() {
        guard assistScanning else { return }
        assistScanning = false
        if !wantsActiveScan {
            central?.stopScan()
        }
    }

    private func writeGattPayloadOnQueue(_ payload: Data) {
        guard !payload.isEmpty,
              let p = activePeripheral,
              let writeCh = writeCharacteristic,
              p.state == .connected
        else {
            return
        }
        let writeType: CBCharacteristicWriteType = writeCh.properties.contains(.writeWithoutResponse)
            ? .withoutResponse
            : .withResponse
        let chunkLen = max(20, p.maximumWriteValueLength(for: writeType))
        if isEstablished && chunkLen > lastReportedMaxWrite {
            lastReportedMaxWrite = chunkLen
            try? beanSession.onMtuUpdated(maxWriteLen: chunkLen, at: .now())
        }
        var offset = 0
        while offset < payload.count {
            let end = min(offset + chunkLen, payload.count)
            let slice = payload.subdata(in: offset..<end)
            p.writeValue(slice, for: writeCh, type: writeType)
            offset = end
        }
    }

    private func scheduleMtuPollIfNeededOnQueue(peripheral: CBPeripheral, writeChar: CBCharacteristic) {
        let writeType: CBCharacteristicWriteType = writeChar.properties.contains(.writeWithoutResponse)
            ? .withoutResponse
            : .withResponse
        guard lastReportedMaxWrite <= 20 else { return }
        mtuPollGeneration &+= 1
        let expectedGen = mtuPollGeneration
        let targetID = peripheral.identifier
        pollMtuStepOnQueue(
            expectedGen: expectedGen,
            targetID: targetID,
            writeType: writeType,
            remaining: 40
        )
    }

    private func pollMtuStepOnQueue(
        expectedGen: UInt64,
        targetID: UUID,
        writeType: CBCharacteristicWriteType,
        remaining: Int
    ) {
        bleQueue.asyncAfter(deadline: .now() + .milliseconds(60)) { [weak self] in
            guard let self,
                  self.isEstablished,
                  self.mtuPollGeneration == expectedGen,
                  let currentP = self.activePeripheral,
                  currentP.identifier == targetID,
                  currentP.state == .connected
            else {
                return
            }
            let updated = max(20, currentP.maximumWriteValueLength(for: writeType))
            if updated > self.lastReportedMaxWrite {
                self.lastReportedMaxWrite = updated
                try? self.beanSession.onMtuUpdated(maxWriteLen: updated, at: .now())
                self.drainTransportCommandsOnQueue()
                self.onEvent?()
                return
            }
            if remaining > 1 {
                self.pollMtuStepOnQueue(
                    expectedGen: expectedGen,
                    targetID: targetID,
                    writeType: writeType,
                    remaining: remaining - 1
                )
            }
        }
    }

    public func centralManagerDidUpdateState(_ central: CBCentralManager) {
        if central.state == .poweredOn {
            if pendingOneClickPairAfterPowerOn {
                pendingOneClickPairAfterPowerOn = false
                if (try? beanSession.statusSnapshot().phase) == .unpaired {
                    try? beanSession.pairOneClick(at: .now())
                }
            }
            drainTransportCommandsOnQueue()
            if let req = pendingConnectRequest {
                pendingConnectRequest = nil
                startConnectOnQueue(
                    central: central,
                    targetMac: req.targetMac,
                    peripheralHint: req.peripheralHint
                )
            } else if wantsActiveScan {
                startForegroundScanOnQueue(central: central)
            }
            onEvent?()
        } else if central.state == .poweredOff || central.state == .unauthorized || central.state == .unsupported {
            assistScanning = false
            if isEstablished {
                isEstablished = false
                try? beanSession.onDisconnected(at: .now())
                onEvent?()
            }
        }
    }

    public func centralManager(
        _ central: CBCentralManager,
        didDiscover peripheral: CBPeripheral,
        advertisementData: [String: Any],
        rssi RSSI: NSNumber
    ) {
        discoveredPeripherals[peripheral.identifier] = peripheral

        let serviceUUIDs = (advertisementData[CBAdvertisementDataServiceUUIDsKey] as? [CBUUID] ?? [])
            + (advertisementData[CBAdvertisementDataOverflowServiceUUIDsKey] as? [CBUUID] ?? [])
            + Array((advertisementData[CBAdvertisementDataServiceDataKey] as? [CBUUID: Data] ?? [:]).keys)
        let serviceMatched = serviceUUIDs.contains {
            $0 == Self.serviceUUID || $0.uuidString.uppercased().contains("F5DA")
        }
        let mfrData = (advertisementData[CBAdvertisementDataManufacturerDataKey] as? Data) ?? Data()
        let localName = (advertisementData[CBAdvertisementDataLocalNameKey] as? String) ?? peripheral.name

        if mfrData.count >= 6 {
            knownPeripheralsByMac[Data(mfrData.prefix(6))] = peripheral
        }

        if assistScanning {
            let macMatched: Bool
            if let targetMac = connectingTargetMac, mfrData.count >= 6 {
                macMatched = Array(mfrData.prefix(6)) == targetMac
            } else {
                macMatched = false
            }
            let hintMatched = (connectingTargetMac == nil)
                && (connectingPeripheralHint == peripheral.identifier.uuidString)

            if macMatched || hintMatched {
                stopAssistScanOnQueue()
                if let prev = activePeripheral, prev.identifier != peripheral.identifier {
                    central.cancelPeripheralConnection(prev)
                }
                activePeripheral = peripheral
                peripheral.delegate = self
                if peripheral.state == .connected {
                    peripheral.discoverServices(nil)
                } else if peripheral.state != .connecting {
                    central.connect(peripheral, options: nil)
                }
            }
        }

        guard serviceMatched || (localName?.isEmpty == false) || mfrData.count >= 7 else {
            return
        }

        let clampedRSSI = Int16(clamping: RSSI.intValue)
        try? beanSession.onDiscovered(
            peripheralId: peripheral.identifier.uuidString,
            localName: localName,
            rssi: clampedRSSI,
            serviceMatched: serviceMatched,
            manufacturerData: mfrData,
            at: .now()
        )
        drainTransportCommandsOnQueue()
        onEvent?()
    }

    public func centralManager(_ central: CBCentralManager, didConnect peripheral: CBPeripheral) {
        logger.info("Connected GATT peripheral id=\(peripheral.identifier.uuidString, privacy: .public)")
        stopAssistScanOnQueue()
        activePeripheral = peripheral
        writeCharacteristic = nil
        notifyCharacteristic = nil
        peripheral.delegate = self
        peripheral.discoverServices(nil)
    }

    public func centralManager(
        _ central: CBCentralManager,
        didFailToConnect peripheral: CBPeripheral,
        error: (any Error)?
    ) {
        guard peripheral.identifier == activePeripheral?.identifier, !assistScanning else { return }
        isEstablished = false
        try? beanSession.onDisconnected(at: .now())
        drainTransportCommandsOnQueue()
        onEvent?()
    }

    public func centralManager(
        _ central: CBCentralManager,
        didDisconnectPeripheral peripheral: CBPeripheral,
        error: (any Error)?
    ) {
        guard peripheral.identifier == activePeripheral?.identifier else { return }
        let wasEstablished = isEstablished
        isEstablished = false
        mtuPollGeneration &+= 1
        writeCharacteristic = nil
        notifyCharacteristic = nil
        if wasEstablished {
            logger.info("Anker Bean disconnected; scheduling auto-reconnect")
            try? beanSession.onDisconnected(at: .now())
            drainTransportCommandsOnQueue()
            onEvent?()
        }
    }

    public func peripheral(_ peripheral: CBPeripheral, didDiscoverServices error: (any Error)?) {
        let services = peripheral.services ?? []
        guard !services.isEmpty else {
            central?.cancelPeripheralConnection(peripheral)
            return
        }
        let ordered = services.sorted { lhs, _ in lhs.uuid == Self.serviceUUID }
        for service in ordered {
            peripheral.discoverCharacteristics(nil, for: service)
        }
    }

    public func peripheral(
        _ peripheral: CBPeripheral,
        didDiscoverCharacteristicsFor service: CBService,
        error: (any Error)?
    ) {
        let chars = service.characteristics ?? []
        for ch in chars where ch.uuid == Self.writeCharacteristicUUID {
            if writeCharacteristic == nil {
                writeCharacteristic = ch
            }
        }
        for ch in chars where ch.uuid == Self.notifyCharacteristicUUID {
            if ch.properties.contains(.notify) || ch.properties.contains(.indicate) {
                notifyCharacteristic = ch
                peripheral.setNotifyValue(true, for: ch)
            }
        }
        if let notifyCh = notifyCharacteristic, notifyCh.isNotifying {
            completeGattReadyIfPossibleOnQueue(peripheral: peripheral)
        }
    }

    public func peripheral(
        _ peripheral: CBPeripheral,
        didUpdateNotificationStateFor characteristic: CBCharacteristic,
        error: (any Error)?
    ) {
        if error != nil {
            central?.cancelPeripheralConnection(peripheral)
            return
        }
        guard characteristic.uuid == Self.notifyCharacteristicUUID, characteristic.isNotifying else {
            return
        }
        notifyCharacteristic = characteristic
        completeGattReadyIfPossibleOnQueue(peripheral: peripheral)
    }

    private func completeGattReadyIfPossibleOnQueue(peripheral: CBPeripheral) {
        guard !isEstablished,
              let writeCh = writeCharacteristic,
              let notifyCh = notifyCharacteristic,
              notifyCh.isNotifying
        else {
            return
        }
        let writeType: CBCharacteristicWriteType = writeCh.properties.contains(.writeWithoutResponse)
            ? .withoutResponse
            : .withResponse
        let maxWrite = max(20, peripheral.maximumWriteValueLength(for: writeType))
        isEstablished = true
        connectingTargetMac = nil
        connectingPeripheralHint = nil
        lastReportedMaxWrite = maxWrite

        logger.info("Anker Bean GATT ready id=\(peripheral.identifier.uuidString, privacy: .public) maxWrite=\(maxWrite, privacy: .public)")
        try? beanSession.onConnected(
            peripheralId: peripheral.identifier.uuidString,
            maxWriteLen: maxWrite,
            at: .now()
        )
        drainTransportCommandsOnQueue()
        scheduleMtuPollIfNeededOnQueue(peripheral: peripheral, writeChar: writeCh)
        onEvent?()
    }

    public func peripheral(
        _ peripheral: CBPeripheral,
        didUpdateValueFor characteristic: CBCharacteristic,
        error: (any Error)?
    ) {
        guard error == nil,
              characteristic.uuid == Self.notifyCharacteristicUUID,
              let value = characteristic.value,
              !value.isEmpty
        else {
            return
        }
        try? beanSession.onGattNotify(value, at: .now())
        drainTransportCommandsOnQueue()
        onEvent?()
    }
}
