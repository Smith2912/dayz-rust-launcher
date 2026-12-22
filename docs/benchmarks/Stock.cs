using System;
using System.IO;
using System.Collections.Generic;
using System.Reflection;
using System.Diagnostics;
using System.Threading;
using Launcher.Steam.Servers;
using Launcher.ViewModels.Servers.Sources;
using SharedResources;
using SteamLayerWrap;
class Stock
{
    static Stopwatch clock = new Stopwatch();
    static string root = Environment.GetEnvironmentVariable("DAYZ_BENCH_DIR");
    static int Main(string[] args)
    {
        AppDomain.CurrentDomain.AssemblyResolve += (s, e) =>
        {
            string name = new AssemblyName(e.Name).Name;
            string f = name == "DayZLauncher" ? Path.Combine(root, "DayZLauncher.exe") : Path.Combine(root, "Launcher", name + ".dll");
            return File.Exists(f) ? Assembly.LoadFrom(f) : null;
        };
        try { return Measure(int.Parse(args[0])); }
        catch (Exception ex) { Console.WriteLine(ex); return 2; }
    }
    class Results
    {
        public string label;
        public HashSet<string> seen = new HashSet<string>();
        public void OnBatch(object sender, ServerListSourceExtendedRawEventArgs e)
        {
            lock (seen)
            {
                long ms = clock.ElapsedMilliseconds;
                foreach (var row in e.Servers)
                {
                    if (row.ConnectionEndPoint == null || String.IsNullOrWhiteSpace(row.Name)) continue;
                    if (!seen.Add(row.ConnectionEndPoint.ToString())) continue;
                    int n = seen.Count;
                    if (n == 1 || n == 100 || n == 250 || n == 1000 || n == 5000 || n == 9000)
                        Console.WriteLine("{0} {1} {2}", label, n, ms);
                }
            }
        }
        public void Count() { lock (seen) Console.WriteLine("{0} count={1} elapsed={2}", label, seen.Count, clock.ElapsedMilliseconds); }
    }
    static int Measure(int limit)
    {
        typeof(ServerBrowserService).Assembly.GetType("Launcher.Steam.AppId.SteamBuildType", true).GetMethod("Init").Invoke(null, null);
        Launcher.AppCore.Services.KnownPathsHelper.Init();
        var api = new SteamAPIWrap();
        api.SetRaiseSubscribedItemsListChanged(false);
        api.SetRaiseAddonListChanged(false);
        api.SetRaisePublishedItemsListChanged(false);
        var tags = TagFactory.GetAllTags().ToArray();
        var result = api.Init(tags, tags, new int[] { 221100 }, true);
        Console.WriteLine("Steam init {0}, app {1}", result, api.AppID);
        if (!api.IsInitialized || api.AppID != 221100) return 3;
        var service = new ServerBrowserService(api.MatchmakingService, api.ServerRulesService, new Version(1, 30, 164, 484), api.ServerFavoritesService);
        var type = typeof(InternetServerListSource).Assembly.GetType("Launcher.ViewModels.Servers.Sources.OfficialServerListSource", true);
        var official = (ServerListSource)Activator.CreateInstance(type, new object[] { null, service, ListType.Official });
        var community = new InternetServerListSource(null, service, ListType.Community);
        var o = new Results { label = "Official" }; var c = new Results { label = "Community" };
        official.ExpandedRaw += o.OnBatch;
        community.ExpandedRaw += c.OnBatch;
        official.Completed += (s, e) => Console.WriteLine("Official directory ended {0}", clock.ElapsedMilliseconds);
        community.Completed += (s, e) => Console.WriteLine("Community directory ended {0}", clock.ElapsedMilliseconds);
        var cancel = new CancellationTokenSource();
        var runner = new SteamAPIRunner(new Utils.LockedWrapper<ISteamAPIWrap>(api));
        runner.SetCheckPublishedContent(false);
        runner.SetCheckSubscribedContent(false);
        runner.Run();
        clock.Start();
        official.RefreshAsync(cancel.Token);
        community.RefreshAsync(cancel.Token);
        for (int i = 1; i <= limit; i++)
        {
            Thread.Sleep((int)Math.Max(0, i * 1000 - clock.ElapsedMilliseconds));
            if (i == 5 || i % 10 == 0 || i == limit) { o.Count(); c.Count(); }
        }
        cancel.Cancel();
        runner.Stop();
        Thread.Sleep(200);
        api.Shutdown();
        GC.KeepAlive(official); GC.KeepAlive(community);
        return 0;
    }
}
