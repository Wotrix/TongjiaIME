using System;
using System.Collections.Generic;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Input;
using System.Windows.Media;

internal sealed partial class Wizard {
    FrameworkElement reader;
    RichTextBox article;
    Button readerSource;
    string currentDocument;
    int typeSize = 16;
    readonly Stack<string> visited = new Stack<string>();
    readonly Dictionary<string,double> offsets = new Dictionary<string,double>();

    void InitReader() {
        reader = Get<FrameworkElement>("Reader");
        article = Get<RichTextBox>("Article");
        Get<FrameworkElement>("ReaderBar").MouseLeftButtonDown += (s,e) => window.DragMove();
        Get<Button>("Terms").Click += (s,e) => OpenReader("Terms");
        Get<Button>("Privacy").Click += (s,e) => OpenReader("Privacy");
        Get<Button>("BackReader").Click += (s,e) => BackReader();
        Get<RadioButton>("ReadTerms").Click += (s,e) => ShowDocument("Terms");
        Get<RadioButton>("ReadPrivacy").Click += (s,e) => ShowDocument("Privacy");
        Get<Button>("Smaller").Click += (s,e) => ResizeArticle(-2);
        Get<Button>("Larger").Click += (s,e) => ResizeArticle(2);
    }

    void OpenReader(string name) {
        readerSource = Get<Button>(name);
        install.IsDefault = false;
        Get<UIElement>("Page").Visibility = Visibility.Hidden;
        reader.Visibility = Visibility.Visible;
        ShowDocument(name);
    }

    void BackReader() {
        if (visited.Count != 0) {
            ShowDocument(visited.Pop());
            return;
        }
        offsets[currentDocument] = article.VerticalOffset;
        currentDocument = null;
        reader.Visibility = Visibility.Collapsed;
        Get<UIElement>("Page").Visibility = Visibility.Visible;
        install.IsDefault = true;
        readerSource.Focus();
    }

    void ResizeArticle(int delta) {
        double fraction = article.VerticalOffset / Math.Max(1, article.ExtentHeight - article.ViewportHeight);
        typeSize = Math.Max(14, Math.Min(22, typeSize + delta));
        RenderArticle();
        article.ScrollToVerticalOffset(fraction * Math.Max(0, article.ExtentHeight - article.ViewportHeight));
        article.UpdateLayout();
    }

    void ShowDocument(string name) {
        if (currentDocument == name) return;
        if (currentDocument != null) offsets[currentDocument] = article.VerticalOffset;
        currentDocument = name;
        bool tabs = visited.Count == 0;
        Get<UIElement>("ReadingTabs").Visibility = tabs ? Visibility.Visible : Visibility.Collapsed;
        Get<RadioButton>("ReadTerms").IsChecked = name == "Terms";
        Get<RadioButton>("ReadPrivacy").IsChecked = name == "Privacy";
        string title = name == "Terms" ? "用户协议" : name == "Privacy" ? "隐私政策" :
                       name == "License" ? "GPL-3.0 许可证" : "第三方声明";
        Get<TextBlock>("ReferenceTitle").Text = tabs ? "" : title;
        AutomationProperties.SetName(article, title);
        RenderArticle();
        double offset;
        article.Focus();
        article.ScrollToVerticalOffset(offsets.TryGetValue(name, out offset) ? offset : 0);
        article.UpdateLayout();
    }

    static Brush Ink(byte r, byte g, byte b) {
        return new SolidColorBrush(Color.FromRgb(r,g,b));
    }
    static readonly Brush BodyInk = Ink(58,56,71), TitleInk = Ink(32,30,42),
        MetaInk = Ink(106,103,121), LinkInk = Ink(103,63,201);

    void RenderArticle() {
        Get<Button>("Smaller").IsEnabled = typeSize > 14;
        Get<Button>("Larger").IsEnabled = typeSize < 22;
        var doc = new FlowDocument {
            FontFamily=window.FontFamily, FontSize=typeSize, Foreground=BodyInk,
            TextAlignment=TextAlignment.Left
        };
        string source = Text(currentDocument);
        if (currentDocument == "License") {
            // The license is plain text. Preserve its line breaks, indentation and punctuation.
            doc.Blocks.Add(new Paragraph(new Run(source)) { LineHeight=typeSize * 1.56 });
        } else {
            foreach (string line in source.Split('\n')) {
                var paragraph = FormatLine(line.TrimEnd('\r',' ','\\'));
                if (paragraph != null) doc.Blocks.Add(paragraph);
            }
        }
        article.Document = doc;
        article.UpdateLayout();
    }

    // Only the Markdown constructs used in the bundled legal files are interpreted.
    Paragraph FormatLine(string source) {
        string line = source.TrimStart();
        if (line.Length == 0 || line == "---" || Regex.IsMatch(line, @"^\|[\s:|\-]+\|$")) return null;
        var p = new Paragraph();
        double before = 0, after = 10, indent = 0;
        double size = typeSize;
        Match heading = Regex.Match(line, @"^(#{1,3}) +");
        Match item = Regex.Match(line, @"^(\d+\.|-) +");
        if (heading.Success) {
            int depth = heading.Groups[1].Length;
            line = line.Substring(heading.Length);
            size += depth == 1 ? 8 : depth == 2 ? 3 : 1;
            before = depth == 1 ? 0 : 13;
            p.Foreground = TitleInk;
            p.FontWeight = FontWeights.Medium;
        } else if (Regex.IsMatch(line, @"^\*\*(更新日期|软件名称|版权所有)\*\*")) {
            size -= 2;
            p.Foreground = MetaInk;
            after = 2;
            line = line.Replace("**","");
        } else if (item.Success) {
            indent = source.Length > line.Length ? 26 : 0;
            p.TextIndent = -size * 1.35;
            indent -= p.TextIndent;
            if (item.Groups[1].Value == "-") line = "•   " + line.Substring(item.Length);
            after = 7;
        } else if (line.StartsWith("|")) {
            line = Regex.Replace(line.Trim('|',' '), @"\s*\|\s*", "  ·  ");
            size -= 1;
        } else {
            before = 8;
        }
        p.Margin = new Thickness(indent,before,0,after);
        p.FontSize = size;
        p.LineHeight = Math.Round(size * (heading.Success ? 1.4 : 1.68));
        line = line.Replace("[`LICENSE`](LICENSE)（GPL-3.0）", "[GPL-3.0 许可证](LICENSE)")
                   .Replace("[`PRIVACY.md`](PRIVACY.md)（隐私政策）", "[隐私政策](PRIVACY.md)");
        AddSpans(p.Inlines, line);
        return p;
    }

    static readonly Regex Spans = new Regex(@"\*\*(.+?)\*\*|`([^`]+)`|\[([^\]]+)\]\(([^)]+)\)");

    void AddSpans(InlineCollection spans, string line) {
        int start = 0;
        foreach (Match match in Spans.Matches(line)) {
            if (match.Index > start) spans.Add(new Run(line.Substring(start, match.Index - start)));
            if (match.Groups[1].Success) {
                var bold = new Span { FontWeight=FontWeights.Medium, Foreground=TitleInk };
                AddSpans(bold.Inlines, match.Groups[1].Value);
                spans.Add(bold);
            } else if (match.Groups[2].Success) {
                spans.Add(new Run(match.Groups[2].Value) { Foreground=TitleInk });
            } else {
                string label = match.Groups[3].Value.Trim('`');
                string file = match.Groups[4].Value;
                string next = file == "LICENSE" ? "License" : file == "NOTICE.md" ? "NoticeFile" :
                              file == "PRIVACY.md" ? "Privacy" : null;
                if (next == null) {
                    spans.Add(new Run(label == file ? label : label + " (" + file + ")"));
                } else {
                    var link = new Hyperlink(new Run(label)) { Foreground=LinkInk, Cursor=Cursors.Hand, ToolTip=file };
                    link.Click += (s,e) => {
                        visited.Push(currentDocument);
                        ShowDocument(next);
                    };
                    spans.Add(link);
                }
            }
            start = match.Index + match.Length;
        }
        if (start < line.Length) spans.Add(new Run(line.Substring(start)));
    }
}
