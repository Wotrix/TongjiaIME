using System;
using System.IO;
using System.Diagnostics;
using System.Windows.Threading;
using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Imaging;


internal sealed partial class Wizard {
    readonly Window window;
    readonly Button install, customize;
    readonly CheckBox voice, context, consent;
    readonly ComboBox scheme;
    readonly FrameworkElement options;
    readonly TextBlock notice, edition;
    bool expanded;
    bool finished;
    int generation;

    T Get<T>(string id) where T:class { return (T)window.FindName(id); }
    static Stream Resource(string name) { return Assembly.GetExecutingAssembly().GetManifestResourceStream(name); }
    static string Text(string name) {
        using (var r = new StreamReader(Resource(name))) return r.ReadToEnd();
    }

    Wizard() {
        using (var xaml = Resource("Window.xaml")) window = (Window)XamlReader.Load(xaml);
        using (var logo = Resource("Logo.png")) {
            var image = BitmapFrame.Create(logo, BitmapCreateOptions.None, BitmapCacheOption.OnLoad);
            window.Icon = image;
        }
        Get<TextBlock>("Version").Text = "V " + Text("Version").Trim();
#if PREVIEW
        Get<TextBlock>("Version").Text += "   ·   安装预览";
        window.Title = "桐家输入法 · 安装预览";
#endif
        window.MouseLeftButtonDown += (s,e) => {
            if (Get<FrameworkElement>("TitleBar").IsMouseOver) window.DragMove();
        };
        Get<Button>("Minimize").Click += (s,e) => window.WindowState = WindowState.Minimized;
        Get<Button>("Close").Click += (s,e) => window.Close();
        scheme = Get<ComboBox>("Scheme");
        scheme.ItemsSource = Text("Schemes").Trim().Split('|');
        scheme.SelectedIndex = 0;
        voice = Get<CheckBox>("Voice");
        context = Get<CheckBox>("Context");
        voice.Checked += UpdateEdition;
        voice.Unchecked += UpdateEdition;
        context.Checked += UpdateEdition;
        context.Unchecked += UpdateEdition;
        options = Get<FrameworkElement>("Options");
        notice = Get<TextBlock>("Notice");
        edition = Get<TextBlock>("Edition");
        consent = Get<CheckBox>("Consent");
        consent.Checked += (s,e) => notice.Visibility = Visibility.Hidden;
        InitReader();
        customize = Get<Button>("Customize");
        customize.Click += (s,e) => Expand(!expanded);
        install = Get<Button>("Install");
        install.Click += OnInstall;
        foreach (string id in new [] { "Brand", "Actions", "Options", "Arrow" }) {
            var item = Get<UIElement>(id);
            item.RenderTransform = item.RenderTransform.Clone();
        }
        install.ApplyTemplate();
        var cap = (Border)install.Template.FindName("Cap", install);
        var scale = new ScaleTransform();
        cap.RenderTransform = scale;
        Action<double> resize = amount => {
            Animate(scale, ScaleTransform.ScaleXProperty, amount, 95);
            Animate(scale, ScaleTransform.ScaleYProperty, amount, 95);
        };
        System.ComponentModel.DependencyPropertyDescriptor.FromProperty(
            Button.IsPressedProperty, typeof(Button)).AddValueChanged(install,
            (s,e) => resize(install.IsPressed ? .973 : 1));
        Get<Button>("Quit").Click += (s,e) => RequestExit();
        Get<Button>("Stop").Click += (s,e) => ConfirmExit(true);
        Get<Button>("Stay").Click += (s,e) => ConfirmExit(false);
        window.KeyDown += (s,e) => {
            if (e.Key != Key.Escape || e.Handled || scheme.IsDropDownOpen) return;
            if (reader.IsVisible) BackReader();
            else if (Get<UIElement>("Overlay").IsVisible) ConfirmExit(false);
            else if (expanded) Expand(false);
            else window.Close();
            e.Handled = true;
        };
        window.Closing += (s,e) => {
            if (!finished) {
                e.Cancel = true;
                if (reader.IsVisible) BackReader();
                else if (!locked && !cancelled) ConfirmExit(true);
            } else if (complete && Get<CheckBox>("OpenSettings").IsChecked == true) {
                try { Publish("open-settings", "1"); } catch (IOException) { }
            }
        };
    }

    IInputElement previousFocus;
    void ConfirmExit(bool open) {
        var layer = Get<UIElement>("Overlay");
        if (layer.IsVisible == open) return;
        if (open) previousFocus = Keyboard.FocusedElement;
        var page = Get<UIElement>("Page");
        page.IsEnabled = !open;
        bool soften = open && !SystemParameters.HighContrast;
        page.Effect = soften ? new System.Windows.Media.Effects.BlurEffect { Radius = 12 } : null;
        page.Opacity = soften ? .65 : 1;
        install.IsDefault = !open;
        Get<Button>("Stay").IsDefault = open;
        layer.Visibility = open ? Visibility.Visible : Visibility.Hidden;
        if (open) {
            Get<Border>("Question").Focus();
            var y = new TranslateTransform(0,7);
            Get<Border>("Question").RenderTransform = y;
            Animate(y, TranslateTransform.YProperty, 0, 135);
        } else {
            Keyboard.Focus(previousFocus ?? customize);
        }
    }

    void UpdateEdition(object sender, RoutedEventArgs args) {
        edition.Text = voice.IsChecked == true ? (context.IsChecked == true ? "完整版" : "语音版")
            : (context.IsChecked == true ? "上下文版" : "键盘版");
    }

    static void Animate(Animatable obj, DependencyProperty property, double value, int ms) {
        double from = (double)obj.GetValue(property);
        obj.BeginAnimation(property, null);
        obj.SetValue(property, value);
        if (!SystemParameters.ClientAreaAnimation || SystemParameters.HighContrast || from == value) {
            return;
        }
        var animation = new DoubleAnimation(from, value, TimeSpan.FromMilliseconds(ms)) {
            FillBehavior = FillBehavior.Stop, EasingFunction = new CubicEase { EasingMode=EasingMode.EaseOut }
        };
        obj.BeginAnimation(property, animation);
    }

    void Slide(string id, double y) {
        var offset = (TranslateTransform)Get<UIElement>(id).RenderTransform;
        Animate(offset, TranslateTransform.YProperty, y, 210);
    }

    void Expand(bool show) {
        expanded = show;
        if (!show && options.IsKeyboardFocusWithin) customize.Focus();
        if (show) options.Visibility = Visibility.Visible;
        int token = ++generation;
        options.IsEnabled = show;
        Slide("Brand", show ? -51 : 0);
        Slide("Actions", show ? 17 : 0);
        Slide("Options", show ? 0 : -7);
        Animate((RotateTransform)Get<UIElement>("Arrow").RenderTransform, RotateTransform.AngleProperty,
            show ? 180 : 0, 175);
        var opacity = (double)options.Opacity;
        options.BeginAnimation(UIElement.OpacityProperty, null);
        options.Opacity = show ? 1 : 0;
        if (SystemParameters.ClientAreaAnimation && !SystemParameters.HighContrast) {
            options.Opacity = opacity;
            var fade = new DoubleAnimation(opacity, show ? 1 : 0, TimeSpan.FromMilliseconds(show ? 155 : 95)) {
                BeginTime = TimeSpan.FromMilliseconds(show ? 45 : 0), FillBehavior=FillBehavior.HoldEnd
            };
            if (!show) fade.Completed += (s,e) => { if (generation==token) options.Visibility=Visibility.Hidden; };
            options.BeginAnimation(UIElement.OpacityProperty,fade);
        } else if (!show) options.Visibility = Visibility.Hidden;
        if (show && customize.IsKeyboardFocused && !customize.IsMouseOver) scheme.Focus();
    }

    void OnInstall(object sender, RoutedEventArgs args) {
        if (finished) { window.Close(); return; }
        if (retryPending) { RetryPrerequisite(); return; }
        if (consent.IsChecked != true) {
            notice.Visibility = Visibility.Visible;
            consent.Focus();
            return;
        }
#if PREVIEW
        finished=true;
        if (expanded) Expand(false);
        Get<UIElement>("Agreement").Visibility=Visibility.Hidden;
        customize.Visibility=Visibility.Hidden;
        Get<TextBlock>("Heading").Text="预览完成";
        edition.Text="未安装或更改任何输入法";
        install.Content="关闭";
        install.Focus();
#else
        BeginInstall();
#endif
    }

    readonly string folder = AppDomain.CurrentDomain.BaseDirectory;
    readonly DispatcherTimer poll = new DispatcherTimer();
    Process owner;
    bool installing, locked, cancelled, complete;
    int lastStatus = -1;

    void Connect(string[] args) {
        if (args.Length != 4 || args[2].Length != 5) throw new ArgumentException();
        owner = Process.GetProcessById(int.Parse(args[0]));
        bool full = args[1] == "full";
        string flags = args[2];
        voice.IsChecked = full && flags[0] == '1';
        context.IsChecked = full && flags[1] == '1';
        if (!full) {
            voice.Visibility = context.Visibility = Visibility.Collapsed;
            Get<CheckBox>("Desktop").HorizontalAlignment = HorizontalAlignment.Center;
            Get<FrameworkElement>("ModelRow").HorizontalAlignment = HorizontalAlignment.Center;
        }
        Get<CheckBox>("Desktop").IsChecked = flags[2] == '1';
        var def = Get<CheckBox>("DefaultIme");
        def.IsChecked = flags[3] == '1';
        if (def.IsChecked != true) def.Visibility = Visibility.Collapsed;
        if (flags[4] == '0') Get<CheckBox>("OpenSettings").Visibility = Visibility.Collapsed;
        int index = int.Parse(args[3]);
        if (index < 0) {
            scheme.ItemsSource = new string[] { "保留当前方案" };
            scheme.IsEnabled = false;
            index = 0;
        }
        scheme.SelectedIndex = index;
        UpdateEdition(null, null);
        window.Title = "安装桐家输入法";
        window.Closed += (s,e) => {
            poll.Stop();
            if (!installing && !complete) {
                try { Publish("exit", "1"); } catch (IOException) { }
            }
        };
        window.ContentRendered += (s,e) => {
            if (poll.IsEnabled) return;
            Publish("ready", Process.GetCurrentProcess().Id.ToString());
            poll.Interval = TimeSpan.FromMilliseconds(120);
            poll.Tick += PollStatus;
            poll.Start();
        };
    }

    void Publish(string name, string value) {
        string path = Path.Combine(folder, name);
        File.WriteAllText(path + ".part", value, System.Text.Encoding.ASCII);
        File.Move(path + ".part", path);
    }

    static string Flag(CheckBox box) { return box.IsChecked == true ? "1" : "0"; }

    void BeginInstall() {
        if (installing || scheme.SelectedIndex < 0) return;
        string choices = Flag(voice) + Flag(context) + Flag(Get<CheckBox>("Desktop"))
            + Flag(Get<CheckBox>("DefaultIme")) + scheme.SelectedIndex.ToString("00");
        try { Publish("selection", choices); }
        catch (IOException) {
            notice.Text = "无法提交安装选项，请关闭后重试";
            notice.Visibility = Visibility.Visible;
            return;
        }
        installing = true;
        if (expanded) Expand(false);
        Get<UIElement>("Agreement").Visibility = Visibility.Collapsed;
        notice.Visibility = Visibility.Collapsed;
        install.Visibility = Visibility.Collapsed;
        customize.Visibility = Visibility.Collapsed;
        Get<TextBlock>("Heading").Text = "正在安装";
        Get<TextBlock>("QuestionText").Text = "确定要取消安装吗？";
        Get<Button>("Quit").Content = "取消安装";
        Get<Button>("Stop").Visibility = Visibility.Visible;
        Get<FrameworkElement>("Meter").Visibility = Visibility.Visible;
        edition.Text = "正在准备";
    }

    void RequestExit() {
        if (locked) return;
        if (installing) {
            if (!cancelled) {
                try { Publish("cancel", "1"); }
                catch (IOException) { return; }
                cancelled = true;
                ConfirmExit(false);
                retryPending = false;
                install.Visibility = Visibility.Collapsed;
                edition.Text = "正在取消";
                Get<Button>("Stop").Visibility = Visibility.Hidden;
            }
            return;
        }
        finished = true;
        window.Close();
    }

    bool retryPending;

    void ShowPrerequisite(int status) {
        retryPending = status <= -12;
        locked = !retryPending;
        ConfirmExit(false);
        var close = Get<Button>("Close");
        close.IsEnabled = !locked;
        close.Opacity = locked ? .4 : 1;
        Get<Button>("Stop").Visibility = retryPending ? Visibility.Visible : Visibility.Hidden;
        Get<FrameworkElement>("Meter").Visibility = retryPending ? Visibility.Collapsed : Visibility.Visible;
        Get<ProgressBar>("Progress").IsIndeterminate = !retryPending;
        var heading = Get<TextBlock>("Heading");
        heading.Text = "正在安装";
        switch (status) {
            case -10: edition.Text = "正在检查安装环境"; break;
            case -11: edition.Text = "正在安装 Microsoft Edge WebView2"; break;
            case -12:
                heading.Text = "请先添加简体中文";
                edition.Text = "在 Windows 语言设置中添加「中文（简体，中国）」后重试";
                break;
            case -14:
                heading.Text = "WebView2 安装未完成";
                edition.Text = "请检查网络连接，或手动安装 WebView2 运行时后重试";
                break;
            case -15:
                heading.Text = "检测到其他版本的桐家";
                edition.Text = "请先注销其他目录中的桐家输入法，再重试安装";
                break;
            case -17:
                heading.Text = "下载未完成";
                edition.Text = "请检查网络后重试，已校验的分包会保留";
                break;
            case -16:
                heading.Text = "安装文件校验失败";
                edition.Text = "请重新获取桐家安装包";
                break;
            default:
                heading.Text = "无法检查安装环境";
                edition.Text = "请检查 Windows PowerShell 和系统语言设置后重试";
                break;
        }
        install.Visibility = retryPending ? Visibility.Visible : Visibility.Collapsed;
        if (retryPending) {
            install.Content = "重试";
            install.Focus();
        }
    }

    void RetryPrerequisite() {
        try { Publish("retry", "1"); }
        catch (IOException) { edition.Text = "无法重新检查，请重新运行安装程序"; return; }
        lastStatus = -10;
        ShowPrerequisite(-10);
    }

    static string ActivationMessage(int status) {
        string cause;
        switch (status % 100) {
            case 1: return "安装文件校验失败，请重新获取安装包（201）";
            case 2: return "未能注册输入法，请检查其他版本是否仍在运行（202）";
            case 41: cause = "无法读取系统语言"; break;
            case 42: cause = "无法初始化个人设置"; break;
            case 43: cause = "未能启动输入服务"; break;
            case 44: cause = "输入服务未响应"; break;
            case 45: cause = "未能添加输入方案"; break;
            default: cause = "未能完成用户配置"; break;
        }
        return cause + (status >= 300 ? "，自动恢复未完成" : "，已撤回本次切换") + "（" + status + "）";
    }

    static readonly string[] Transfers = { "语言模型", "主词典", "键盘模型", "长上下文模型", "离线语音" };

    void ShowTransfer(int status) {
        int part = -status / 1000 - 1, percent = -status % 1000;
        if (part < 0 || part >= Transfers.Length || percent > 100) return;
        if (lastStatus > -1000) {
            locked = retryPending = false;
            var close = Get<Button>("Close");
            close.IsEnabled = true;
            close.Opacity = 1;
            Get<Button>("Stop").Visibility = Visibility.Visible;
            install.Visibility = Visibility.Collapsed;
            Get<FrameworkElement>("Meter").Visibility = Visibility.Visible;
            Get<TextBlock>("Heading").Text = "正在下载";
        }
        edition.Text = Transfers[part] + "   " + percent + "%";
        var bar = Get<ProgressBar>("Progress");
        bar.IsIndeterminate = false;
        bar.Value = percent * .75;
    }

    void PollStatus(object sender, EventArgs args) {
        if (owner.HasExited) { finished=true; window.Close(); return; }
        if (!installing) return;
        int status;
        try {
            using (var file = new FileStream(Path.Combine(folder,"progress"), FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
            using (var reader = new StreamReader(file)) {
                if (!int.TryParse(reader.ReadToEnd(), out status)) return;
            }
        } catch (IOException) { return; }
        if (status == -3) { finished=true; window.Close(); return; }
        if (status == lastStatus || File.Exists(Path.Combine(folder, "retry"))) return;
        if (status <= -1000) {
            if (!cancelled) ShowTransfer(status);
            lastStatus = status;
            return;
        }
        if (status <= -10) {
            if (!cancelled) ShowPrerequisite(status);
            lastStatus = status;
            return;
        }
        if (lastStatus <= -10) {
            retryPending = locked = false;
            Get<ProgressBar>("Progress").IsIndeterminate = false;
            Get<Button>("Close").IsEnabled = true;
            Get<Button>("Close").Opacity = 1;
            Get<Button>("Stop").Visibility = Visibility.Visible;
            install.Visibility = Visibility.Collapsed;
            Get<FrameworkElement>("Meter").Visibility = Visibility.Visible;
            Get<TextBlock>("Heading").Text = "正在安装";
        }
        lastStatus = status;
        if (status >= 94 || status == -2) {
            locked = true;
            ConfirmExit(false);
            Get<Button>("Stop").Visibility = Visibility.Hidden;
            Get<Button>("Close").IsEnabled = false;
            Get<Button>("Close").Opacity = .4;
        }
        if (status >= 100 || status == -2) {
            installing = locked = false;
            complete = status >= 100 && status <= 102;
            finished = true;
            Get<Button>("Close").IsEnabled = true;
            Get<Button>("Close").Opacity = 1;
            Get<TextBlock>("Heading").Text = complete ? "安装完成" : "未完成安装";
            edition.Text = status >= 200 ? ActivationMessage(status) :
                status == 102 ? "可按 Win + 空格选择桐家输入法" :
                status == 101 ? "已将桐家设为默认输入法" : complete ? "桐家输入法" : "请重新运行安装程序";
            Get<FrameworkElement>("Meter").Visibility = Visibility.Collapsed;
            install.Visibility = Visibility.Visible;
            install.Content = complete ? "完成" : "关闭";
            if (complete) Get<UIElement>("After").Visibility = Visibility.Visible;
            install.Focus();
            return;
        }
        if (!locked && cancelled) return;
        edition.Text = status >= 98 ? "正在启动输入法" : status >= 96 ? "正在注册输入法" :
            status >= 94 ? "正在校验文件" : "正在解压";
        var progress = Get<ProgressBar>("Progress");
        if (SystemParameters.ClientAreaAnimation && !SystemParameters.HighContrast)
            progress.BeginAnimation(ProgressBar.ValueProperty, new DoubleAnimation(progress.Value, status,
                TimeSpan.FromMilliseconds(140)));
        else progress.Value = status;
    }

    [STAThread]
    static int Main(string[] args) {
        try {
            var app = new Application();
            var ui = new Wizard();
#if !PREVIEW
            ui.Connect(args);
#endif
            return app.Run(ui.window);
        } catch (Exception ex) {
            Console.Error.WriteLine(ex);
            return 1;
        }
    }
}
