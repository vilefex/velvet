import UIKit

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
        guard let windowScene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: windowScene)
        window.tintColor = Theme.accent
        window.rootViewController = RootTabBarController()
        window.makeKeyAndVisible()
        self.window = window
        AppEnvironment.shared.sceneDidBecomeReady()
    }

    func sceneDidEnterBackground(_ scene: UIScene) {
        BackgroundUpdater.schedule()
    }

    func sceneWillEnterForeground(_ scene: UIScene) {
        AppEnvironment.shared.sceneDidBecomeReady()
    }
}
