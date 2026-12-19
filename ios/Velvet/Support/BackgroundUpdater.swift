import BackgroundTasks
import Network
import UIKit

/// Background library updates through `BGTaskScheduler`.
///
/// * `app.velvet.Velvet.refresh` – `BGAppRefreshTask`, short opportunistic runs.
/// * `app.velvet.Velvet.library-update` – `BGProcessingTask` that requires network, for the full update.
///
/// Both run the core's `updateLibrary()`. The core refuses a second concurrent update (`Busy`), so a
/// background run never duplicates a manual one; `cancelLibraryUpdate()` is called when iOS expires the
/// task, after which the task is completed and the next run is scheduled again.
enum BackgroundUpdater {
    static let refreshID = "app.velvet.Velvet.refresh"
    static let processingID = "app.velvet.Velvet.library-update"
    static let enabledKey = "backgroundUpdatesEnabled"

    /// Seconds between runs: the earliest begin date; iOS decides the real time.
    private static let refreshInterval: TimeInterval = 4 * 3600
    private static let processingInterval: TimeInterval = 12 * 3600

    static var isEnabled: Bool {
        get { UserDefaults.standard.object(forKey: enabledKey) as? Bool ?? true }
        set {
            UserDefaults.standard.set(newValue, forKey: enabledKey)
            if newValue { schedule() } else { cancelScheduled() }
        }
    }

    /// Must be called before the app finishes launching.
    static func register() {
        BGTaskScheduler.shared.register(forTaskWithIdentifier: refreshID, using: nil) { task in
            handle(task)
        }
        BGTaskScheduler.shared.register(forTaskWithIdentifier: processingID, using: nil) { task in
            handle(task)
        }
    }

    static func schedule() {
        guard isEnabled else { return }
        let scheduler = BGTaskScheduler.shared
        let refresh = BGAppRefreshTaskRequest(identifier: refreshID)
        refresh.earliestBeginDate = Date(timeIntervalSinceNow: refreshInterval)
        let processing = BGProcessingTaskRequest(identifier: processingID)
        processing.requiresNetworkConnectivity = true
        processing.requiresExternalPower = false
        processing.earliestBeginDate = Date(timeIntervalSinceNow: processingInterval)
        // Replacing pending requests of the same identifier is what `submit` does; errors (simulator,
        // Background App Refresh disabled by the user) are expected and harmless.
        try? scheduler.submit(refresh)
        try? scheduler.submit(processing)
    }

    static func cancelScheduled() {
        BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: refreshID)
        BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: processingID)
    }

    // MARK: Running

    private static let lock = NSLock()
    private static var running = false

    private static func handle(_ task: BGTask) {
        // The next run is requested first, so a crash or expiration never ends the chain.
        schedule()

        lock.lock()
        let alreadyRunning = running
        running = true
        lock.unlock()
        if alreadyRunning || core.isLibraryUpdateRunning() {
            // Another update (manual or an earlier background task) is in flight; nothing to duplicate.
            if alreadyRunning == false { setIdle() }
            task.setTaskCompleted(success: true)
            return
        }

        let work = Task.detached(priority: .utility) { () -> Bool in
            guard await NetworkProbe.isOnline() else { return false }   // no network: try again next time
            do {
                let summary = try await core.updateLibrary()
                _ = await core.trackSyncPending()
                core.downloadsResume()
                return !summary.cancelled && !summary.offline
            } catch {
                return false
            }
        }

        task.expirationHandler = {
            core.cancelLibraryUpdate()
            work.cancel()
        }

        Task.detached {
            let success = await work.value
            setIdle()
            task.setTaskCompleted(success: success)
        }
    }

    private static func setIdle() {
        lock.lock()
        running = false
        lock.unlock()
    }
}

/// One-shot reachability check (the core also reports `offline` when requests fail).
enum NetworkProbe {
    static func isOnline(timeout: TimeInterval = 2) async -> Bool {
        await withCheckedContinuation { continuation in
            let monitor = NWPathMonitor()
            let queue = DispatchQueue(label: "app.velvet.network-probe")
            var finished = false
            let finish: (Bool) -> Void = { value in
                queue.async {
                    guard !finished else { return }
                    finished = true
                    monitor.cancel()
                    continuation.resume(returning: value)
                }
            }
            monitor.pathUpdateHandler = { path in finish(path.status == .satisfied) }
            monitor.start(queue: queue)
            queue.asyncAfter(deadline: .now() + timeout) { finish(false) }
        }
    }
}
