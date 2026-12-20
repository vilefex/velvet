import UIKit

final class RootTabBarController: UITabBarController {
    override func viewDidLoad() {
        super.viewDidLoad()
        viewControllers = [
            nav(LibraryViewController(), "Library", "books.vertical"),
            nav(UpdatesViewController(), "Updates", "clock.badge"),
            nav(BrowseViewController(), "Browse", "safari"),
            nav(DownloadsViewController(), "Downloads", "arrow.down.circle"),
            nav(MoreViewController(), "More", "ellipsis")
        ]
    }

    private func nav(_ vc: UIViewController, _ title: String, _ symbol: String) -> UINavigationController {
        let nav = UINavigationController(rootViewController: vc)
        nav.tabBarItem = UITabBarItem(title: title, image: UIImage(systemName: symbol), selectedImage: nil)
        return nav
    }
}
