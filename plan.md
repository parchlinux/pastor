# برنامه جامع بازطراحی، بهینه‌سازی و ادغام مدیریت سخت‌افزار در پارچ استور

**برنچ:** `hardware`
**مخازن مرتبط:**
- `pastor` (پارچ استور): `/home/sohi/parch/experiment/pastor`
- `parch-driver-manager`: `/home/sohi/parch/code/parch-driver-manager`

---

## ۱. اهداف اصلی

1. **رفع مصرف بالای رم و کندی در جستجو** (پاک‌سازی مسیر داغ در `pastor-aur`، `pastor-alpm`، `pastor-flatpak` و `pastor-ui`).
2. **یکدست‌سازی UI/UX و حذف شلوغی** در کل برنامه (از جمله بازطراحی `Parch Doctor` و سایدبار).
3. **ادغام تشخیص خودکار سخت‌افزار و مدیریت درایور** از `parch-driver-manager` داخل پارچ استور با همان زبان طراحی بومی.
4. **یکپارچه‌سازی بومی با منوی راست‌کلیک میزکارهای KDE و GNOME** (مثل KDE Discover / GNOME Software: راست‌کلیک روی یک برنامه در منوی اپ‌ها → Uninstall / App Details مستقیم داخل پارچ استور باز شود).
5. **رفع باگ‌های عمیق‌تر عملکردی، همزمانی، منطقی و AppImage** که در ممیزی کد پیدا شدند.

---

## ۲. مشکلات عملکردی و مصرف رم فعلی

### ۲.۱. بحرانی (بیشترین اثر روی رم و CPU در سرچ)

1. **فراخوانی N باره `libalpm` روی نتایج بی‌سقف AUR**
   - فایل: `crates/pastor-aur/src/backend.rs` (خطوط 103 تا 113) و `crates/pastor-alpm/src/backend/search.rs` (خطوط 489 تا 498)
   - مشکل: نتایج AUR RPC هیچ سقفی (`truncate`) ندارند. برای هر نتیجه در حلقه، `self.alpm.get_installed_pkg_version(&rpc.name)` صدا زده می‌شود که هر بار یک `libalpm::Alpm` handle جدید از دیسک باز و می‌بندد.
   - راه‌حل:
     - اعمال سقف روی نتایج سرچ AUR (مثلاً ۵۰ نتیجهٔ برتر بر اساس امتیاز/محبوبیت).
     - خواندن لیست/نسخه بسته‌های نصب‌شده با **یک** handle مشترک `alpm` (یا یک `HashMap<String, String>` یک‌بار ساخته‌شده در هر کوئری).

2. **ساخت struct سنگین `Package` قبل از فیلتر و `truncate` در ALPM**
   - فایل: `crates/pastor-alpm/src/backend/search.rs` (خطوط 150 تا 205)
   - مشکل: برای همهٔ تطابق‌های تمام syncdbها و کل `catalog.by_pkgname` ابتدا `build_package(...)` اجرا می‌شود (کلون `description`، `screenshots`، `dependencies` و چندین `to_lowercase()` روی هر بسته)، و تازه در انتها `truncate(100)` انجام می‌شود. همچنین `localdb.pkg(name)` دو بار برای هر بسته صدا زده می‌شود.
   - راه‌حل:
     - امتیازدهی روی ساختار سبک (فقط `score` + نام بسته یا ارجاع به بسته).
     - `sort` و `truncate(100)` **قبل** از ساخت `Package`.
     - حذف lookup تکراری `localdb.pkg(name)`.

3. **بی‌سقف بودن نتایج Flatpak و کلون سنگین**
   - فایل: `crates/pastor-flatpak/src/backend.rs` (خطوط 459 تا 562)
   - مشکل: هیچ سقفی روی نتایج سرچ وجود ندارد و `build_package` برای تمام تطابق‌ها فیلدهای حجیم (`description`، `screenshots`، `dependencies`، `changelog`) را کلون می‌کند.
   - راه‌حل:
     - امتیازدهی سبک، مرتب‌سازی و `truncate(100)` قبل از `build_package`.

4. **کلون‌های چندلایه و عدم reuse ویجت در لیست نتایج**
   - فایل: `crates/pastor-ui/src/views/package_list_view.rs` (خطوط 157 تا 278 و 459 تا 485)
   - مشکل:
     - `apply()` کل `all_packages` را یک‌بار در `visible` کلون می‌کند و دوباره برای `PackageObject::new(p.clone())` کلون می‌کند.
     - `SignalListItemFactory` در `connect_bind` به‌جای reuse کردن ویجت‌های ساخته‌شده در `connect_setup`، هر بار درخت ویجت ردیف/کارت را از صفر می‌سازد.
     - هر دو `ListView` و `GridView` هم‌زمان به یک `NoSelection<ListStore>` وصل هستند حتی وقتی فقط یکی نمایش داده می‌شود.
   - راه‌حل:
     - نگه داشتن `Package` درون `Rc<Package>` یا جلوگیری از کلون کامل هنگام فیلتر/مرتب‌سازی.
     - ساخت ویجت در `connect_setup` و به‌روزرسانی صرفاً فیلدها در `connect_bind`.
     - اتصال مدل فقط به view فعال (`list` یا `grid`).

5. **ادامه یافتن تسک‌های سرچ قبلی در پس‌زمینه**
   - فایل: `crates/pastor-ui/src/window/search.rs` (خطوط 98 تا 128)
   - مشکل: هنگام تایپ سریع یا عوض کردن صفحه، فقط نتیجه در UI دور ریخته می‌شود (`search_gen`) اما تسک‌های `tokio` روی ALPM / AUR HTTP / Flatpak تا پایان اجرا ادامه پیدا می‌کنند.
   - راه‌حل:
     - نگهداری `JoinHandle` یا `CancellationToken` برای سرچ فعال و لغو واقعی سرچ قبلی هنگام شروع سرچ جدید.

### ۲.۲. مصرف رم پایه (Baseline Memory) و رندر

1. **تکرار کامل متادیتا در `AlpmCatalog`**
   - فایل: `crates/pastor-alpm/src/appstream.rs` (خطوط 37 تا 43)
   - مشکل: دو `HashMap` جداگانه (`by_pkgname` و `by_id`) هر دو نسخهٔ کامل `AlpmAppMetadata` را نگه می‌دارند.
   - راه‌حل: استفاده از `Arc<AlpmAppMetadata>` یا ذخیرهٔ ایندکس `usize` روی یک `Vec<AlpmAppMetadata>`.
2. **بارگذاری هم‌زمان تصاویر در thread اصلی**
   - فایل: `crates/pastor-ui/src/views/package_row.rs` (خط 27)
   - مشکل: `gtk4::Image::from_file(path)` به‌صورت هم‌زمان هنگام bind شدن ردیف اجرا می‌شود.
   - راه‌حل: کش کردن آیکون‌های سبک یا بارگذاری غیرهم‌زمان/محدود به اندازهٔ نمایش.
3. **بار هم‌زمان صفحهٔ Explore در startup**
   - فایل: `crates/pastor-ui/src/views/explore_view.rs` (خطوط 89 تا 207)
   - مشکل: ۶ فراخوانی `get_by_category` به‌همراه `curated_picks` به‌صورت هم‌زمان هنگام شروع برنامه اجرا می‌شوند.
   - راه‌حل: اولویت‌بندی یا بارگذاری تدریجی بخش‌ها.

### ۲.۳. باگ‌های عمیق‌تر کشف‌شده در ممیزی کد

1. **سینک شبکه هنگام باز کردن صفحه `Installed`**
   - فایل: `crates/pastor-store/src/lib.rs` (خط 367) و `crates/pastor-alpm/src/backend/search.rs` (خطوط 386 تا 422)
   - مشکل: `get_installed()` متد `get_updates()` را صدا می‌زند و آن هم `user_alpm.syncdbs_mut().update(false)` را اجرا می‌کند؛ همچنین وقتی `user_updates` خالی است، دوباره یک `alpm.sync_sysupgrade(false)` دوم اجرا می‌کند.
2. **سرچ کامل تمام بک‌اندها فقط برای باز کردن جزئیات یک بسته**
   - فایل: `crates/pastor-store/src/lib.rs` (خط 472)
   - مشکل: `get_alternatives()` متد `search_raw(short_name)` را صدا می‌زند (شامل درخواست زنده HTTP به AUR).
3. **درخواست‌های HTTP متوالی و بدون کش در `Explore`**
   - فایل: `crates/pastor-flatpak/src/backend.rs` (خطوط 714 تا 766)
   - مشکل: `curated_picks()` سه درخواست متوالی `ureq::get` (بدون `Agent` مشترک و proxy از env، با تایم‌اوت ۴ ثانیه = تا ۱۲ ثانیه معطلی) می‌زند و نتیجه را کش نمی‌کند.
4. **فراخوانی blocking (`git` و `makepkg`) روی threadهای `tokio`**
   - فایل: `crates/pastor-aur/src/backend.rs` (خطوط 66، 409 و 659)
   - مشکل: `repo.sync()` و `extract_dependencies()` بدون `tokio::task::spawn_blocking` اجرا می‌شوند.
5. **اجرای دوباره‌ی `cleanup_stale_caches()` هنگام استارت‌آپ**
   - فایل: `crates/pastor-store/src/lib.rs` (خط 55) و `crates/pastor-alpm/src/appstream.rs` (خط 91)
6. **احتمال Deadlock در `FlatpakBackend`**
   - فایل: `crates/pastor-flatpak/src/backend.rs` (خطوط 333 و 450)
   - مشکل: `search()` قفل `self.catalog.read()` را نگه می‌دارد و `build_package()` دوباره همان قفل را می‌گیرد (خوانش re-entrant روی `std::sync::RwLock` در لینوکس با writer منتظر می‌تواند deadlock شود).
7. **حلقه بی‌نهایت CPU در `update_checker.rs` هنگام بسته شدن کانال**
   - فایل: `crates/pastor-ui/src/update_checker.rs` (خطوط 54 تا 60)
   - مشکل: داخل `tokio::select!` فقط `Ok(tx_event)` هندل شده و حالت‌های `Lagged` / `Closed` مدیریت نمی‌شوند.
8. **دانلود اسکرین‌شات بدون proxy و بدون سقف حجم فایل**
   - فایل: `crates/pastor-ui/src/views/package_details_view/screenshots.rs` (خطوط 78 تا 85)
9. **گزینهٔ Sandbox در UI کاملاً بی‌اثر است (تصمیم نهایی: حذف کامل)**
   - فایل: `crates/pastor-aur/src/backend.rs` (خطوط 54 تا 56) در برابر UI (`package_row.rs` خطوط 339 و 600، `package_details_view/actions.rs` خط 227)
   - مشکل: متد `set_sandbox_for_package` عملاً خالی است ولی کنترل آن هنوز در UI نمایش داده می‌شود.
   - تصمیم قطعی: کنترل sandbox فعلاً کاملاً از UI و API حذف می‌شود تا در آینده به‌صورت درست پیاده‌سازی شود.
10. **تشخیص اشتباه `UpdateAvailable` در ALPM**
    - فایل: `crates/pastor-alpm/src/backend/builder.rs` (خط 132)
    - مشکل: مقایسه نسخه با `inst_ver != pkg.version().as_str()` انجام می‌شود نه `alpm::vercmp(...) > 0`.
11. **احتمال تخصیص آیکون اشتباه در `icon_map`**
    - فایل: `crates/pastor-store/src/lib.rs` (خطوط 240 تا 250)
    - مشکل: کلید فقط بخش آخر نام بعد از `.` است و ممکن است بین بسته‌های مختلف برخورد (collision) ایجاد کند.
12. **چک نشدن خودکار به‌روزرسانی‌های رسمی بدون روت (فقط AUR چک می‌شود)**
    - فایل: `crates/pastor-alpm/src/backend/privileged.rs` (خطوط 9 تا 24) و `crates/pastor-alpm/src/backend/search.rs` (خطوط 384 تا 422)
    - مشکل: `get_user_syncdb_path()` فقط دایرکتوری `~/.cache/pastor/syncdb` و symlink `local` را می‌سازد ولی زیرپوشهٔ `sync/` را ایجاد نمی‌کند؛ همچنین خط 387 خطای `user_alpm.syncdbs_mut().update(false)` را با `let _ =` بی‌صدا می‌بلعد. در نتیجه بررسی بدون روت مخازن رسمی (ALPM) بی‌سر‌وصدا شکست می‌خورد و فقط AUR که مستقیم به API شبکه وصل است آپدیت برمی‌گرداند.
    - راه‌حل (تصمیم قطعی): ساخت صریح `sync/` در `user_syncdb`، ثبت لاگ خطا به‌جای `let _ =`، اجرای سینک خودکار بدون روت فقط در `update_checker` با بازهٔ قابل‌تنظیم در `Settings` (**پیش‌فرض: هر ۳ روز یک‌بار**) و دکمه Refresh دستی در `Updates`؛ باز کردن `Installed` هرگز سینک شبکه نزند.
13. **عدم اجرای قابل‌اتکای autostart (`pastor --hidden`) هنگام ورود به میزکار**
    - فایل: `data/com.parchlinux.pastor-autostart.desktop` (نصب‌شده در `/etc/xdg/autostart/com.parchlinux.pastor.desktop`) و `crates/pastor-ui/src/app.rs` (خط 335)
    - مشکل: باید مسیر اجرای `--hidden` در شروع سشن (آمادگی tray / `ksni`، تاخیر/race در بالا آمدن دسکتاپ، وضعیت single-instance و وجود فایل autostart) بررسی و اصلاح شود تا پارچ استور واقعاً در شروع سیستم در پس‌زمینه بالا بیاید و به‌روزرسانی‌ها را چک کند.

### ۲.۴. باگ‌های مدیریت AppImage

فایل: `crates/pastor-core/src/appimage/manage.rs`

1. **تشخیص اشتباه ابزارهای نصب‌شده از پکیج منیجر/دستی به‌عنوان AppImage (مثل Android Studio)**
   - خطوط 137 تا 142: شرط `if !is_appimage_ext && !in_apps_dir && !parsed.appimage_managed` باعث می‌شود هر فایل `.desktop` که مسیر `Exec=` آن داخل `~/Applications` باشد (حتی ابزارهای extract‌شده یا نصب‌شده با ابزار دیگر مثل JetBrains/Android Studio) به‌اشتباه AppImage تشخیص داده شود.
   - راه‌حل: اعتبارسنجی دقیق‌تر با ترکیب پسوند `.AppImage`، بررسی بایت‌های magic / ELF payload، یا وجود متادیتای واقعی (`X-Pastor-Managed=true`، `X-AppImage-*` یا قرار گرفتن داخل `~/Applications/.installed/`).
2. **باقی ماندن فایل `.desktop` هنگام حذف AppImage**
   - خطوط 405 تا 438: `uninstall_appimage` فقط تک‌مسیر `installed.desktop_path` را حذف می‌کند. اگر `desktop_path` برابر `None` باشد یا بیش از یک فایل `.desktop` (یا لینک/کپی) در `~/.local/share/applications` به همان `exec_path` اشاره کند، فایل دسکتاپ یتیم باقی می‌ماند.
   - راه‌حل: هنگام حذف، تمام فایل‌های `.desktop` داخل `XDG_DATA_HOME/applications` (و `~/.local/share/applications`) که `Exec`/`TryExec` آن‌ها به همان فایل یا `install_dir` حذف‌شده اشاره می‌کند پاک شوند و سپس `update-desktop-database` اجرا شود.

---

## ۳. مشکلات UI/UX و نبودِ یکدستی

1. **نبودِ یک الگوی صفحه (Page Shell) واحد**
   - `explore_view.rs`: تمام‌عرض (بدون `adw::Clamp`)، کاروسل با گرادینت بنفش/آبی و اسکلتون متحرک.
   - `package_list_view.rs`: با `adw::Clamp(1080)` و یک کادر جستجوی داخلی اضافه.
   - `updates_view.rs`: بدون `adw::Clamp`، خطا با `adw::Banner` و لودینگ با `Spinner` وسط صفحه.
   - `doctor_view.rs`: با `adw::Clamp(1080)`، اما یک تیتر `title-2` **تکراری** زیر `AdwHeaderBar` دارد و از `adw::Banner` به‌عنوان نوار لودینگ استفاده می‌کند.

2. **سایدبار شلوغ**
   - فایل: `crates/pastor-ui/src/window/sidebar.rs` (خطوط 80 تا 144)
   - گروه‌های Discover (۳ مورد)، System (۵ مورد: Parch Doctor، Snapshots، Deb Installer، AppImages، Bulk Install) و تمام دسته‌بندی‌ها در سطح اول کنار هم چیده شده‌اند. افزودن `Drivers` به این ساختار شلوغی را تشدید می‌کند.

3. **دو `SearchEntry` هم‌زمان و مبهم**
   - یکی در سایدبار (`sidebar.rs:73`) برای جستجوی سراسری و یکی بالای لیست بسته‌ها (`package_list_view.rs:411`) برای فیلتر محلی.

4. **شلوغی `Parch Doctor`**
   - فایل: `crates/pastor-ui/src/views/doctor_view.rs`
   - هر ۴ بخش (`Configuration Drift / .pacnew`، `Orphaned Packages`، `Package Cache Storage`، `Database Lock Status`) به‌صورت هم‌زمان و طولانی روی یک صفحه ریخته شده‌اند.

5. **شلوغی بصری در `styles.rs` و `package_row.rs`**
   - فایل: `crates/pastor-ui/src/styles.rs`
   - وجود ۸ نوع badge کپسولی رنگی با حاشیه (`world`، `void`، `arch`، `aur`، `flatpak`، `bootc`، `waydroid`، `update`).
   - گرادینت بنفش/آبی پیش‌فرض روی `.hero-banner`.
   - دکمه‌های `pill` پررنگ (`suggested-action` / `destructive-action`) روی تک‌تک ردیف‌ها به‌طوری‌که تمرکز بصری از بین می‌رود.
   - نوارهای رنگی چپ روی `.transaction-bar-*` و اسکلتون‌های متحرک `.skeleton-card`.

6. **استفاده از `search_raw` در جستجوی اصلی**
   - نمایش موارد تکراری و کتابخانه‌های سیستمی کنار اپلیکیشن‌ها در نتایج جستجو.

---

## ۴. جهت طراحی واحد (Design Direction)

**رویکرد:** بومی، آرام و یکدست در چارچوب **میزکار کاربر (Native Desktop Feel / Libadwaita)** بدون تزئینات اضافه.

- **یکپارچه‌سازی با میزکارهای KDE و GNOME (مشابه Discover / GNOME Software):**
  - توسعهٔ `crates/pastor-ui/src/uri_handler.rs` با افزودن مسیر `PastorRoute::Uninstall(String)` (`pastor://uninstall/<pkg>`) در کنار `install`/`details`/`search`/`appstream://` (همیشه با دیالوگ تأیید امن، بدون حذف بی‌صدا).
  - **GNOME:** ثبت و پیاده‌سازی اینترفیس‌های DBus / desktop handler لازم (مثل `appstream://` و سازگاری با درخواست «App Details» در App Grid / Activities از طریق `org.gnome.Software` یا handler معادل + گزینهٔ Search Provider).
  - **KDE Plasma:** اتصال راست‌کلیک «Uninstall» / «Show in Store» در Kickoff / KRunner / منوی اپ‌ها به `pastor` (بررسی مسیر واقعی استفاده‌شده توسط Plasma و KService: پشتیبانی از `x-scheme-handler/appstream`، `pastor://uninstall/<desktop-id-or-pkg>` و در صورت نیاز سرویس DBus/adapter سبک معادل Discover).
  - **تطبیق دقیق شناسه:** نگاشت دقیق `.desktop` ID و نام بستهٔ ALPM/Flatpak/AUR/AppImage در `open_package_fn` تا هنگام کلیک روی «Uninstall» از منوی میزکار، دقیقاً همان برنامه در پارچ استور باز شود.

- **قانون اسکلت صفحه (Shared Page Shell):**
  - عنوان هر صفحه فقط در `AdwHeaderBar` نمایش داده شود (حذف تیترهای تکراری داخل بدنه).
  - همهٔ صفحه‌ها داخل `adw::Clamp` با عرض و حاشیهٔ یکسان قرار بگیرند.
  - سه حالت **Loading**، **Empty** و **Error** در کل برنامه با یک الگوی ثابت (`adw::StatusPage` / spinner ساده) پیاده‌سازی شوند.
  - در کل برنامه فقط **یک** `SearchEntry` سراسری وجود داشته باشد (حذف کادر سرچ تکراری داخل `package_list_view.rs`).

- **ساختار جدید سایدبار:**
  - سطح اول:
    - **Explore** (کاوش)
    - **Installed** (نصب‌شده‌ها)
    - **Updates** (به‌روزرسانی‌ها)
    - **Hardware** (سخت‌افزار و درایورها)
    - **System Tools** (ابزارهای سیستم)
    - **Categories** (دسته‌بندی‌ها در سایدبار باقی می‌ماند)
  - انتقال ابزارهای فرعی به داخل صفحهٔ **System Tools** با ناوبری `AdwNavigationView`:
    - `Parch Doctor`
    - `Snapshots`
    - `Downgrade`
    - `Deb Installer`
    - `AppImages`
    - `Bulk Install`

- **بازطراحی `Parch Doctor`:**
  - بالا: یک کارت/سطر خلاصهٔ وضعیت کوتاه («سیستم سالم است» یا «X مورد نیاز به بررسی دارد» به‌همراه دکمه Refresh).
  - بدنه: ۴ ردیف جمع‌وجور (`AdwActionRow`) برای `.pacnew`، `Orphans`، `Package Cache` و `Database Lock`.
  - اگر بخشی مشکلی ندارد، فقط نشان وضعیت آرام (تیک/عدد صفر) نمایش داده شود.
  - کلیک روی هر ردیفِ دارای مشکل، جزئیات آن بخش را در یک زیرصفحه (sub-page) داخل `NavigationView` باز کند.

- **تمیزکاری `styles.rs`:**
  - حذف گرادینت بنفش/آبی پیش‌فرض از بنر بالای `Explore`.
  - جایگزینی ۸ badge رنگارنگ حاشیه‌دار با متن/تگ خنثی و مینیمال؛ استفاده از رنگ تأکید فقط برای وضعیت‌های معنادار (مثل آپدیت، خطا، یا هشدار AUR).
  - کاهش دکمه‌های پررنگ (`suggested-action` / `destructive-action`) در ردیف‌ها؛ رنگ تأکید اصلی برای اقدام مهم هر صفحه نگه داشته شود.

---

## ۵. معماری ادغام `parch-driver-manager`

### ۵.۱. وضعیت فعلی `parch-driver-manager`
- **`crates/parch-dm-core`**: کرِیت خالص Rust بدون وابستگی GTK؛ شامل:
  - `ParchProbeClient` (اجرای `parchprobe` با fallback روی `sysfs`).
  - `build_probe_report()` (تشخیص `HardwareDevice` در ۴ دسته `Gpu`، `Network`، `Audio`، `Bluetooth`، تشخیص Hybrid GPU، بررسی ناهماهنگی multilib NVIDIA، و تولید `DriverProfile`ها همراه با `recommended` و `warnings`).
  - `PrivilegeJob` و `PrivilegeAction` + `execute_privilege_job()` برای اجرای عملیات privileged و دریافت جریان `HelperEvent`.
- **`crates/parch-dm-helper`**: باینری privileged (`--batch`) برای `parchprobe install/remove/auto`، `pacman -S/-Rs`، تغییر `/etc/mkinitcpio.conf`، blacklist ماژول و `systemctl`.

### ۵.۲. محدودیت نسخه‌ها
- `parch-dm-gui` از `gtk4 0.9` / `libadwaita 0.7` استفاده می‌کند، در حالی که `pastor` روی `gtk4 0.11` / `libadwaita 0.9` است.
- **تصمیم معماری:** `parch-dm-gui` وارد نمی‌شود؛ فقط **`parch-dm-core`** به‌عنوان وابستگی اضافه می‌شود و UI بخش سخت‌افزار به‌صورت بومی داخل `pastor-ui` ساخته می‌شود.

### ۵.۳. تصمیم‌های نهایی معماری (قطعی‌شده)
1. **crate داخلی `crates/pastor-drivers`:** منطق `parch-dm-core` به‌عنوان یک crate داخلی در همین workspace منتقل می‌شود تا بیلد کاملاً مستقل باشد و هیچ وابستگی به مسیر لوکال یا git repo خارجی نداشته باشد.
2. **پیاده‌سازی نیتیو `parchprobe` داخل `pastor`:** به‌جای فراخوانی باینری خارجی `parchprobe`، منطق تشخیص سخت‌افزار و تطبیق پروفایل/درایور به‌صورت نیتیو به زبان Rust داخل همین پشته (داخل `crates/pastor-drivers`) پیاده‌سازی می‌شود.
3. **ادغام کامل privileged actions از همین ابتدا:** تمام اکشن‌های `parch-dm-helper` (`parchprobe`، `pacman`، `mkinitcpio.conf`، `modprobe.d` blacklist، `systemctl`) مستقیماً وارد worker privileged فعلی `pastor-alpm` می‌شوند تا در کل سیستم فقط **یک** باینری privileged و **یک** polkit policy وجود داشته باشد.
4. **اجرای غیرمسدودکننده و کش گزارش:**
   - اجرای `build_probe_report()` داخل `tokio::task::spawn_blocking`.
   - کش کردن `ProbeReport` در حافظه با قابلیت Refresh دستی تا هر بار تغییر صفحه اسکن مجدد انجام نشود.
5. **اتصال عملیات نصب/حذف به `TransactionBar`:**
   - تبدیل مستقیم رویدادهای worker به `TransactionEvent` تا پیشرفت و لاگ نصب/حذف درایور دقیقاً مثل بقیهٔ نصب‌های استور نمایش داده شوند.
6. **طراحی صفحهٔ `Hardware` (`crates/pastor-ui/src/views/drivers_view.rs`):**
   - پیروی کامل از الگوی `adw::Clamp` + `AdwPreferencesGroup` + `AdwActionRow`.
   - دسته‌بندی شفاف: GPU، Network، Audio، Bluetooth.
   - نمایش واقعی وضعیت هر پروفایل درایور: `Installed`، `Recommended`، یا هشدارهای واقعی (مانند Hybrid GPU یا multilib NVIDIA).
   - دکمهٔ `suggested-action` فقط روی درایور پیشنهادیِ نصب‌نشده.
   - پوشش کامل سه حالت Loading (در حال اسکن سخت‌افزار)، Empty (نیازی به درایور اضافه نیست) و Error (خطا در تشخیص یا دسترسی `pkexec`).
   - نمایش یک اعلان کوتاه و غیرمزاحم در `Explore` یا `System Tools` **فقط** وقتی درایور پیشنهادی نصب‌نشده یا هشدار مهم وجود دارد.

---

## ۶. فازبندی اجرایی

### فاز ۱: بهینه‌سازی سرچ، مصرف رم و رفع باگ‌های حیاتی
- [x] سقف گذاشتن برای نتایج `pastor-aur` (۵۰ مورد) و استفاده از یک `alpm` handle مشترک (`get_installed_pkg_versions_batch`) به‌جای N بار باز کردن DB.
- [x] امتیازدهی سبک و `truncate(100)` قبل از `build_package` در `pastor-alpm/src/backend/search.rs` و حذف lookup تکراری `localdb.pkg`.
- [x] سقف گذاشتن و امتیازدهی سبک قبل از `build_package` در `pastor-flatpak/src/backend.rs`.
- [x] لغو واقعی تسک‌های سرچ قبلی در `crates/pastor-ui/src/window/search.rs` (با `AbortHandle`) و سوئیچ پیش‌فرض به `store.search`.
- [x] حذف کلون‌های اضافی در `apply()` و اتصال مدل فقط به view فعال (`list` یا `grid`) در `crates/pastor-ui/src/views/package_list_view.rs`.
- [x] تبدیل `by_id` در `AlpmCatalog` به `HashMap<String, String>` (اشاره به کلید اصلی در `by_pkgname` و bump کش به `v6`).
- [x] رفع باگ‌های بخش ۲.۳: حذف سینک شبکه از `get_installed()`، رفع deadlock احتمالی `RwLock` در `FlatpakBackend`، استفاده از `alpm::vercmp` در `builder.rs`، انتقال `git`/`makepkg` به `spawn_blocking`، هندل کردن `Lagged`/`Closed` در `update_checker.rs`، کش کردن `curated_picks` و اصلاح `ureq::Agent` (با proxy و سقف حجم ۱۰ MiB برای اسکرین‌شات)، **حذف کامل** کنترل بی‌اثر sandbox از UI و API، رفع برخورد کلید در `icon_map`، اصلاح بررسی بدون روت آپدیت‌های ALPM (`sync/`، عدم بلعیدن خطا و بازهٔ پیش‌فرض هر ۳ روز یک‌بار).
- [ ] بررسی و تست زندهٔ autostart (`pastor --hidden`) روی سشن میزکار (فایل `data/com.parchlinux.pastor-autostart.desktop` و مسیر `--hidden`).
- [x] رفع دو باگ AppImage بخش ۲.۴ در `crates/pastor-core/src/appimage/manage.rs` (اعتبارسنجی دقیق تشخیص AppImage تا Android Studio و ابزارهای مشابه اشتباه گرفته نشوند + پاک‌سازی کامل فایل‌های `.desktop` مرتبط هنگام حذف).

### فاز ۲: یکدست‌سازی UI/UX، بازآرایی ناوبری و ماژولارسازی
- [x] ساخت ساختار ثابت صفحه (`adw::Clamp(960)` یکسان روی `Explore`، `Updates`، `PackageListView` و `Parch Doctor` + حذف تیتر تکراری داخل `Parch Doctor`).
- [x] حذف `SearchEntry` تکراری داخل `package_list_view.rs` و حفظ یک جستجوی سراسری در سایدبار.
- [x] تغییر پیش‌فرض جستجوی اصلی به `store.search` (انجام‌شده در فاز ۱).
- [x] بازآرایی `sidebar.rs` (Explore، Installed، Updates، System Tools، Categories) و ساخت صفحهٔ هاب ماژولار [system_tools_view.rs](crates/pastor-ui/src/views/system_tools_view.rs) برای تمام ابزارهای فرعی.
- [x] بازطراحی `doctor_view.rs` (حذف تیتر تکراری و `Banner`، خلاصهٔ وضعیت واحد + دکمه Refresh یکپارچه، و غیرفعال‌سازی صادقانه دکمهٔ `Remove All Orphans` که قبلاً اشتباهاً `refresh_databases()` صدا می‌زد).
- [x] پاک‌سازی `styles.rs` (حذف گرادینت بنفش بنر، تبدیل badgeهای رنگارنگ حاشیه‌دار به برچسب‌های خنثی و ملایم با رنگ فقط برای AUR و آپدیت، و حذف دکمه‌های `pill` پررنگ از ردیف‌ها).
- [x] بارگذاری تدریجی بخش‌های `explore_view.rs` (استفاده از `glib::timeout_future`).
- [ ] تکمیل تفکیک فایل‌های بسیار بزرگ (`store/lib.rs`، `window/mod.rs`، `flatpak/backend.rs`، `doctor_view.rs`).

### فاز ۳: پیاده‌سازی نیتیو `parchprobe`، `crates/pastor-drivers` و `drivers_view.rs`
- [x] ایجاد `crates/pastor-drivers` (`job.rs`، `probe.rs`، `rules.rs`، `system.rs`) بدون وابستگی GTK.
- [x] پیاده‌سازی نسخه نیتیو Rust از `parchprobe` در `crates/pastor-drivers/src/probe.rs` (خواندن مستقیم PCI/USB از `sysfs` بدون باینری خارجی).
- [x] ادغام مستقیم اکشن‌های privileged درایور (`driver-job`: نصب/حذف پکیج، `mkinitcpio.conf`، `mkinitcpio -P`، `modprobe.d`، blacklist/unblacklist، `systemctl`) داخل worker privileged خود `pastor-alpm`.
- [x] ساخت سرویس `Store::run_driver_job` و اتصال رویدادهای آن به `TransactionBar`.
- [x] پیاده‌سازی ماژولار `crates/pastor-ui/src/views/drivers/` (`mod.rs` و `device_group.rs`) با سه حالت Loading/Empty/Error و افزودن ردیف `Hardware` به سایدبار.
- [x] کش `ProbeReport` در `Store::probe_hardware(force_refresh)` و استفاده از آن در `drivers/mod.rs`.
- [ ] اعلان سبک درایور پیشنهادی در `Explore` (در صورت وجود مورد نصب‌نشده).

### فاز ۴: یکپارچه‌سازی میزکار (KDE/GNOME)، بسته‌بندی و راستی‌آزمایی
- [x] افزودن `PastorRoute::Uninstall(String)` (`pastor://uninstall/<pkg>` / `pastor://remove/<pkg>`) و `PastorRoute::Hardware` (`pastor://hardware` / `pastor://drivers`) به `crates/pastor-ui/src/uri_handler.rs` و اتصال به `window/mod.rs` (همیشه با نمایش صفحهٔ جزئیات برای تأیید امن).
- [x] به‌روزرسانی `data/com.parchlinux.pastor.desktop` با اکشن مستقیم `Hardware & Drivers` (`pastor pastor://hardware`) در کنار `x-scheme-handler/appstream` و `x-scheme-handler/pastor`.
- [ ] پیاده‌سازی سرویس DBus سازگار برای راست‌کلیک مستقیم KDE Kickoff (`Uninstall`) و GNOME App Grid (`App Details`) و تست زنده روی هر دو میزکار.
- [ ] اندازه‌گیری مصرف رم قبل و بعد روی کوئری‌های سنگین (`lib`، `python`، `gnome`).
- [ ] بررسی کیبورد، کنتراست، responsive موبایل (عرض ۳۶۰ پیکسل) و حالت روشن/تاریک روی تمام صفحه‌های جدید و بازطراحی‌شده.

---

## ۷. معیارهای پذیرش

- سرچ‌های عمومی (`lib`، `python`) بدون جهش ناگهانی رم و بدون فریز شدن UI انجام شوند و لغو سرچ قبلی واقعی باشد.
- همهٔ صفحه‌ها (Explore، Installed، Updates، Hardware، Search، System Tools و Parch Doctor) دارای عرض، فاصله‌گذاری، هدر و حالت‌های Loading/Empty/Error یکسان باشند.
- فقط یک کادر جستجوی سراسری وجود داشته باشد.
- `Parch Doctor` در نگاه اول خلاصه و خوانا باشد و جزئیات فقط در صورت وجود مشکل یا با کلیک کاربر باز شوند.
- صفحهٔ `Hardware` سخت‌افزار واقعی (GPU / Network / Audio / Bluetooth) را تشخیص دهد، درایورهای پیشنهادی را نشان دهد و عملیات نصب/حذف را از طریق `TransactionBar` گزارش کند.
- ماژول‌های بزرگ و شلوغی که در این برنامه بازطراحی می‌شوند به زیرماژول‌های کوچک و خوانا شکسته شوند.
- پروژه با `cargo check` و `cargo test` بدون خطا بیلد و اجرا شود.

---

## ۸. برنامه ماژولارسازی فایل‌های شلوغ

فایل‌های بزرگ فعلی (بر اساس تعداد خط) در حین انجام فازهای مرتبط به زیرماژول‌های تک‌مسئولیتی شکسته می‌شوند (بدون بازنویسی غیرضروری بخش‌هایی که تغییری نمی‌کنند):

| فایل فعلی | خطوط | پیشنهاد تفکیک |
|---|---:|---|
| `crates/pastor-store/src/lib.rs` | 1688 | `search.rs` (جستجو، اولویت‌بندی، dedup)، `transactions.rs` (نصب/حذف/لغو و broadcaster)، `maintenance.rs` (doctor، snapshots، deb/appimage) |
| `crates/pastor-ui/src/window/mod.rs` | 1473 | `navigation.rs` (stack، history، title sync)، `shortcuts.rs` (کلیدهای میانبر)، `wiring.rs` (اتصال رویدادهای sidebar/actions) |
| `crates/pastor-flatpak/src/backend.rs` | 1444 | `catalog.rs` (ensure/reload/cache)، `search.rs` (امتیازدهی و دسته‌بندی)، `tx.rs` (install/remove/update) |
| `crates/pastor-ui/src/views/package_row.rs` | 864 | `row.rs` (ردیف لیست)، `card.rs` (کارت گرید)، `action_state.rs` (دکمه‌ها، آیکون و بایندینگ تراکنش) |
| `crates/pastor-ui/src/views/doctor_view.rs` | 712 | `doctor/mod.rs` (خلاصه و ۴ ردیف اصلی)، `doctor/pacnew.rs`، `doctor/orphans.rs`، `doctor/cache.rs` |
| `crates/pastor-ui/src/views/package_list_view.rs` | 695 | `controls.rs` (فیلتر/سورت/تغییر حالت)، `factories.rs` (List/Grid factories قابل reuse)، `mod.rs` |
| `crates/pastor-aur/src/backend.rs` | 699 | `search.rs` (RPC search + سقف + cache نسخه نصب‌شده)، `pipeline.rs` (install/deps/build/verify) |
| `crates/pastor-ui/src/views/drivers_view.rs` (جدید) | — | `drivers/mod.rs` (خلاصه و لیست دستگاه‌ها)، `drivers/device_group.rs` (کارت هر سخت‌افزار)، `drivers/actions.rs` (اجرای job و اتصال به `TransactionBar`) |
| `crates/pastor-core/src/deb.rs` | 1113 | (در صورت نیاز در فاز بعدی) `parse.rs`، `map_deps.rs` |
