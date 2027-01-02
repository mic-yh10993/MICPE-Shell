//! IShellBrowser host + navigation. Semantics mirror the base's
//! IShellBrowserImpl (mirrors the core host): BrowseObject navigates, the default
//! command navigates folders and ShellExecuteEx-opens files, everything
//! else is E_NOTIMPL so the system view keeps its own behaviour.
//!
//! 503 field ruling: in-window folder navigation stays in this
//! window (double-click / Enter / BrowseObject from DefView
//! navigate in place) — the v0.7.16 new-window default stacked
//! a window per folder in VMware. A new window is only for
//! explicit requests (SBSP_NEWBROWSER, context "在新窗口打开",
//! middle click, Ctrl+double-click, Ctrl+N) and for entry
//! points outside a window (desktop / start-menu This PC),
//! which still cascade (lib.rs default_window_rect) so a fresh
//! window never exactly covers an existing one. Closing a
//! window destroys it; it never navigates back. Files open through
//! the token-free association chain (crate::open_pidl), and
//! namespace targets are recognised by CLSID directly — no
//! synchronous GetAttributesOf anywhere on these paths.
//! GPL-3.0-or-later.

use std::ffi::c_void;
use std::ptr::null_mut;

use windows::core::{implement, Error, Interface, Result, GUID, HRESULT, Ref};
use windows::core::BOOL;
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_POINTER, HWND as WHWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{IServiceProvider, IServiceProvider_Impl};
use windows::Win32::System::Ole::{IOleCommandTarget, IOleCommandTarget_Impl, IOleWindow, IOleWindow_Impl, OLECMD, OLECMDTEXT, OLEMENUGROUPWIDTHS};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::Common::ITEMIDLIST as WITEMIDLIST;
use windows::Win32::UI::Shell::{
    ICommDlgBrowser, ICommDlgBrowser_Impl, IFolderView2, IShellBrowser, IShellBrowser_Impl, IShellFolder,
    IShellView, FOLDERSETTINGS, SHBindToObject, SHGetDesktopFolder, SVUIA_ACTIVATE_FOCUS,
};
use windows::Win32::UI::WindowsAndMessaging::{HMENU, MSG};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::Shell::Common::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::{chrome, commands, log, wide, Pidl, State, WM_FE_SELCHANGED};

#[implement(IShellBrowser, ICommDlgBrowser, IServiceProvider, IOleCommandTarget)]
pub struct Browser {
    pub state: *mut State,
}

impl Browser {
    fn st(&self) -> &mut State {
        unsafe { &mut *self.state }
    }
}

fn notimpl() -> Error {
    Error::from_hresult(E_NOTIMPL)
}

impl IOleWindow_Impl for Browser_Impl {
    fn GetWindow(&self) -> Result<WHWND> {
        Ok(WHWND(self.st().hwnd as *mut c_void))
    }
    fn ContextSensitiveHelp(&self, _fentermode: BOOL) -> Result<()> {
        Err(notimpl())
    }
}

impl IShellBrowser_Impl for Browser_Impl {
    fn InsertMenusSB(&self, _hmenushared: HMENU, _lpmenuwidths: *mut OLEMENUGROUPWIDTHS) -> Result<()> {
        Err(notimpl())
    }
    fn SetMenuSB(&self, _hmenushared: HMENU, _holemenures: isize, _hwndactiveobject: WHWND) -> Result<()> {
        Err(notimpl())
    }
    fn RemoveMenusSB(&self, _hmenushared: HMENU) -> Result<()> {
        Err(notimpl())
    }
    fn SetStatusTextSB(&self, _pszstatustext: &windows::core::PCWSTR) -> Result<()> {
        Ok(())
    }
    fn EnableModelessSB(&self, _fenable: BOOL) -> Result<()> {
        Ok(())
    }
    fn TranslateAcceleratorSB(&self, _pmsg: *const MSG, _wid: u16) -> Result<()> {
        Ok(())
    }
    fn BrowseObject(&self, pidl: *const WITEMIDLIST, wflags: u32) -> Result<()> {
        let s = self.st();
        log(&format!("BrowseObject flags=0x{:X}", wflags));
        if wflags & SBSP_NAVIGATEBACK != 0 {
            go_back(s);
            return Ok(());
        }
        if wflags & SBSP_NAVIGATEFORWARD != 0 {
            go_forward(s);
            return Ok(());
        }
        if wflags & SBSP_PARENT != 0 {
            go_up(s);
            return Ok(());
        }
        if pidl.is_null() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        if wflags & SBSP_NEWBROWSER != 0 {
            if let Some(p) = unsafe { Pidl::from_raw(ILClone(pidl as *mut ITEMIDLIST)) } {
                open_new_window(&p);
            }
            return Ok(());
        }
        let target = if wflags & SBSP_RELATIVE != 0 {
            match &s.pidl {
                Some(cur) => unsafe { Pidl::from_raw(ILCombine(cur.as_ptr(), pidl as *mut ITEMIDLIST)) },
                None => unsafe { Pidl::from_raw(ILClone(pidl as *mut ITEMIDLIST)) },
            }
        } else {
            unsafe { Pidl::from_raw(ILClone(pidl as *mut ITEMIDLIST)) }
        };
        match target {
            Some(t) => {
                // 503: a DefView folder browse (double-click,
                // Enter) navigates in THIS window, like the nav
                // pane / breadcrumbs / address bar. Only
                // SBSP_NEWBROWSER above is an explicit new-window
                // browse. Folder detection is CLSID/path based,
                // never GetAttributesOf.
                if t.is_folder_like() {
                    log(&format!("BrowseObject -> same-window known={}", t.known_clsid().unwrap_or("-")));
                    navigate(s, t, true);
                    return Ok(());
                }
                // A file target browsed by DefView opens through
                // the token-free association chain, not a folder
                // bind (which would fail) and not shell32's verb
                // invoke (ERROR_NO_TOKEN in PE).
                log("BrowseObject -> open-file");
                crate::open_pidl(s, t, crate::OpenMode::Default);
                Ok(())
            }
            None => Err(Error::from_hresult(E_FAIL)),
        }
    }
    fn GetViewStateStream(&self, _grfmode: u32) -> Result<windows::Win32::System::Com::IStream> {
        Err(notimpl())
    }
    fn GetControlWindow(&self, _id: u32) -> Result<WHWND> {
        Err(notimpl())
    }
    fn SendControlMsg(&self, _id: u32, _umsg: u32, _wparam: WPARAM, _lparam: LPARAM, _pret: *mut LRESULT) -> Result<()> {
        Err(notimpl())
    }
    fn QueryActiveShellView(&self) -> Result<IShellView> {
        match &self.st().view {
            Some(v) => Ok(v.clone()),
            None => Err(Error::from_hresult(E_FAIL)),
        }
    }
    fn OnViewWindowActive(&self, _pshv: Ref<IShellView>) -> Result<()> {
        Ok(())
    }
    fn SetToolbarItems(&self, _lpbuttons: *const windows::Win32::UI::Controls::TBBUTTON, _nbuttons: u32, _uflags: u32) -> Result<()> {
        Err(notimpl())
    }
}


// ---------------------------------------------------------------------------
// search engine (v0.7.8): one matcher, two lanes - the same spec
// the C++ start menu implements (shell-core/micpe/win11startmenu.cpp),
// so the start-menu search and this file-window search box rank
// identically:
//   wildcard (* ?)        400
//   name prefix           300
//   name substring        200 - hit position (cap 19)
//   pinyin-initial prefix 180   (query is ASCII letters/digits)
//   pinyin-initial substr 150 - hit position (cap 19)
//   fuzzy subsequence     100 - gaps (floor 10)
// Case-insensitive. Lane 1 filters the current folder through
// IncludeObject with this matcher. Lane 2 is a parallel recursive
// traversal (shared directory queue, result/dir caps, generation
// cancellation - the traversal shape of seeyebe's snub/rq/fq, MIT;
// algorithm reimplemented, no code copied): folders that contain
// matches below them stay visible so the user can drill in, and
// the finished traversal posts a refresh that prunes the rest.
// ---------------------------------------------------------------------------

/// GB2312 level-1 hanzi -> pinyin initial, packed as 5-byte
/// entries (4 hex digits of the Unicode codepoint + the initial
/// letter), sorted by codepoint for binary search. Generated
/// from the same GB2312 boundary table the C++ start menu uses
/// (PinyinInitialOfChar), so both search surfaces agree.
const PINYIN_INITIALS: &str = "4e00y4e01d4e03q4e07w4e08z4e09s4e0as4e0bx4e0db4e0ey4e11c4e13z4e14q4e16s4e18q4e19b4e1ay4e1bc4e1cd4e1ds\
4e22d4e24l4e25y4e27s4e2ag4e2by4e2dz4e30f4e32c4e34l4e38w4e39d4e3aw4e3bz4e3dl4e3ej4e43n4e45j4e48m4e49y\
4e4bz4e4cw4e4dz4e4eh4e4ff4e50l4e52p4e53p4e54q4e56g4e58c4e59y4e5dj4e5eq4e5fy4e60x4e61x4e66s4e70m4e71l\
4e73r4e7eq4e86l4e88y4e89z4e8bs4e8ce4e8ey4e8fk4e91y4e92h4e94w4e95j4e9ay4e9bx4ea1w4ea2k4ea4j4ea5h4ea6y\
4ea7c4ea8h4ea9m4eabx4eacj4eadt4eael4eb2q4ebar4ebfy4ec0s4ec1r4ec5j4ec6p4ec7c4ecaj4ecbj4ecdr4ecec4ed1l\
4ed3c4ed4z4ed5s4ed6t4ed7z4ed8f4ed9x4edfq4ee3d4ee4l4ee5y4eeay4eecm4ef0y4ef2z4ef6j4ef7j4efbr4efdf4efff\
4f01q4f0ay4f0dw4f0ej4f0ff4f10f4f11x4f17z4f18y4f19h4f1ah4f1es4f1fw4f20c4f24s4f26l4f2aw4f2fb4f30g4f34b\
4f36l4f38s4f3as4f3cs4f43d4f46d4f4dw4f4ed4f4fz4f50z4f51y4f53t4f55h4f59y4f5bf4f5cz4f60n4f63y4f69p4f6cl\
4f6fy4f70b4f73j4f7fs4f84z4f88c4f8bl4f8ds4f97d4f9bg4f9dy4fa0x4fa3l4fa5j4fa6z4fa7c4fa8q4fa9k4faew4fafh\
4fb5q4fbfb4fc3c4fc4e4fcaj4fcfq4fd0l4fd7s4fd8f4fddb4fdey4fe1x4fe9l4fedj4feex4feff4ff1j4ffaa500db5012d\
5014j5018t5019h501ay501fj5021c5026j502an503az503cz503eq5047j504fp505az505ct5065j5076o5077t507fc5080k\
5085f5088l508db50a3d50a8c50acc50b2a50bbs50cfx50dal50e7s50f3s50f5j50fbp5112r5121l513fe5141y5143y5144x\
5145c5146z5148x5149g514bk514dm5151d5154t515ad515cd5162j5165r5168q516bb516cg516dl5170l5171g5173g5174x\
5175b5176q5177j5178d5179z517by517cj517ds5180j5185n5188g5189r518cc518dz5192m5195m5197r5199x519bj519cn\
51a0g51a4y51acd51aff51b0b51b2c51b3j51b5k51b6y51b7l51bbd51c0j51c4q51c6z51c9l51cbd51ccl51cfj51d1c51dbl\
51ddn51e0j51e1f51e4f51edp51efk51f0h51f3d51f6x51f8t51f9a51fac51fbj51fdh51ffz5200d5201d5203r5206f5207q\
520ak5211x5212h5217l5218l5219z521ag521bc521dc5220s5224p5228p5229l522bb522eg5230d5236z5237s5238q5239s\
523ac523bk523dg5241d5242j5243t524ax524dq5250g5251j5254t5256p5265b5267j5269s526aj526ff5272g527fj5288p\
529bl529dq529eb529fg52a0j52a1w52a3l52a8d52a9z52aan52abj52b1l52b2j52b3l52bfs52c3b52c7y52c9m52cbx52d2l\
52d8k52dfm52e4q52fas52feg52ffw5300y5305b5306c5308x5316h5317b5319c531dz5320j5321k5323x532af5339p533aq\
533by533fn5341s5343q5347s5348w5349h534ab534eh534fx5351b5352z5353z5355d5356m5357n535ab535cb535eb5360z\
5361k5362l5364l5367w536bw536fm5370y5371w5373j5374q5375l5377j5378x537fq5382c5384e5385t5386l5389l538by\
538cy5395c5398l539ah539fy53a2x53a6x53a8c53a9j53bbq53bfx53c1s53c2c53c8y53c9c53caj53cby53ccs53cdf53d1f\
53d4s53d6q53d7s53d8b53d9x53dbp53e0d53e3k53e4g53e5j53e6l53eaz53ebj53ecz53edb53eed53efk53f0t53f2s53f3y\
53f6y53f7h53f8s53f9t53fcd5401y5403c5404g5408h5409j540ad540ct540dm540eh540fl5410t5411x5413x5415l5417m\
541bj541dl541et541fy5420f5426f5427b5428d5429f542bh542ct542dk542es542fq5431z5434w5435c5438x5439c543bw\
543ch543ew5440y5446d5448c544ag5450n5455o5458y545bq545cw5462n5468z5473w5475h5478p547bs547ch547dm5480j\
5486p548bz548ch548ej548fy5490f5492z5495g5496k5499l54a8z54acy54afk54b1z54b3k54b8x54bdy54c0a54c1p54c4h\
54c6d54c7w54c8h54c9z54cdx54cea54d1y54d7h54dfy54e5g54e6o54e8s54e9l54ean54edk54eex54f2z54fab54fch5501y\
5506s5507c5509a5510t5524h552ch552es552fw5531c553et5543k5544z5546s554aa5561f5564p5565s5566l556ap556en\
5578x557ct5580k5582w5584s5587l5589h558ah5598c559cx559dh55a7x55b3z55b7p55bby55c5x55d3s55dcs55e1w55e3s\
55fds5609j560eg5618x561bm5631z5632c5634z5636s563bx563fh564ey5668q566az566cs5676g568eh568ft56a3x56b7r\
56bcj56can56daq56dbs56deh56e0y56e2t56e4d56edy56f0k56f1c56f4w56fag56fdg56fet5703p5706y5708q571ft5723s\
5728z572dg5730d573ac573ej5740z5747j574af574dt574ek574fh5750z5751k5757k575aj575bt575db575ew575ff5760z\
5761p5764k5766t576ap576fp5777k5782c5783l5784l578bx5792l579bd57a2g57a3y57a6k57abd57aek57c2g57c3a57cbm\
57cec57d4p57dfy57e0b57f9p57faj5802t5806d5811q5815d5821b5824d582ak5830y5835d584ct5851s5854t5858t585es\
586bt5883j5885s5892s5893m5899q589ez589fx58a8m58a9d58c1b58d5h58e4r58ebs58ecr58eez58f0s58f3k58f6h58f9y\
5904c5907b590df590fx5915x5916w591ad591cy591fg5927d5929t592at592bf592ey592fh5931s5934t5937y5938k5939j\
593ad5944y5947q5948n5949f594bf594ek594fz5951q5954b5956j5957t5960d5962s5965a5973n5974n5976n5978j5979t\
597dh5982r5984w5986z5987f5988m598ar5992d5993j5996y5999m59a5t59a8f59aen59b9m59bbq59c6m59cbs59d0j59d1g\
59d3x59d4w59day59dcj59e5l59e8y59ecj59fby59ffz5a01w5a03w5a04l5a07j5a18n5a1cn5a1fj5a20s5a25e5a29m5a31y\
5a36q5a46p5a49w5a5ah5a6al5a74y5a76s5a7fx5a92m5a9am5ab3x5ac1j5ac2s5ac9j5accx5ae1d5ae9n5b50z5b54k5b55y\
5b57z5b58c5b59s5b5cz5b5dx5b5fm5b63j5b64g5b66x5b69h5b6al5b70s5b75f5b7ar5b7dn5b81n5b83t5b85z5b87y5b88s\
5b89a5b8bs5b8cw5b8fh5b97z5b98g5b99z5b9ad5b9bw5b9cy5b9db5b9es5ba0c5ba1s5ba2k5ba3x5ba4s5ba6h5baax5babg\
5bb0z5bb3h5bb4y5bb5x5bb6j5bb9r5bbdk5bbeb5bbfs5bc2j5bc4j5bc5y5bc6m5bc7k5bccf5bd0m5bd2h5bd3y5bddq5bdem\
5bdfc5be1g5be5l5be8z5bf8c5bf9d5bfas5bfbx5bfcd5bffs5c01f5c04s5c06j5c09w5c0az5c0fx5c11s5c14e5c16j5c18c\
5c1as5c1dc5c24y5c27y5c31j5c38s5c39y5c3ac5c3cn5c3dj5c3ew5c3fn5c40j5c41p5c42c5c45j5c48q5c49t5c4aj5c4bw\
5c4es5c4fp5c51x5c55z5c5es5c60t5c61l5c65l5c6ft5c71s5c79y5c7fy5c81s5c82q5c94c5c97g5c9bd5ca9y5cadl5cb3y\
5cb8a5cbfk5cd9z5ce1x5ce6l5ce8e5ceay5cedq5cf0f5cfbj5d07c5d0eq5d14c5d16y5d29b5d2dz5d4cq5dcdw5dddc5ddez\
5de1x5de2c5de5g5de6z5de7q5de8j5de9g5debw5deec5df1j5df2y5df3s5df4b5df7x5dfej5e01b5e02s5e03b5e05s5e06f\
5e08s5e0cx5e10z5e15p5e16t5e18l5e1az5e1bb5e1cz5e1dd5e26d5e27z5e2dx5e2eb5e38c5e3dm5e42m5e45f5e4ch5e55m\
5e62c5e72g5e73p5e74n5e76b5e78x5e7bh5e7cy5e7dy5e7fg5e84z5e86q5e87b5e8ac5e8fx5e90l5e93k5e94y5e95d5e97d\
5e99m5e9ag5e9cf5e9ep5e9ff5ea6d5ea7z5eadt5eb6s5eb7k5eb8y5ec9l5ecal5ed3k5ed6l5ef6y5ef7t5efaj5f00k5f02y\
5f03q5f04n5f0ab5f0fs5f13g5f15y5f17f5f18h5f1bc5f1fd5f20z5f25m5f26x5f27h5f2fw5f31r5f39d5f3aq5f52g5f53d\
5f55l5f5dy5f62x5f64t5f66y5f69c5f6ab5f6cb5f6dp5f70z5f71y5f79y5f7bc5f7cb5f80w5f81z5f84j5f85d5f88h5f8ah\
5f8bl5f90x5f92t5f97d5f98p5fa1y5faax5faew5fb7d5fbdh5fc3x5fc5b5fc6y5fccj5fcdr5fd7z5fd8w5fd9m5fe0z5fe7y\
5febk5ff1c5ff5n5ffbx5ffdh5ffff6000h6001t6002s600ez6012n6014z6015p6016b601cl601ds6020d6025j6027x6028y\
602ag602fq603bz6043s604bl604dh6050k6052h6055s6062h6064x6068h6069e606bd606ct606dg606fx6070q6073k6076e\
607cn607fy6084q6089x608dh6094h609fw60a0y60a3h60a6y60a8n60acx60afm60b2b60b8j60bcd60c5q60caj60cbw60d1h\
60d5t60dcx60dfw60e0h60e6d60e7j60e8c60e9c60ebb60edc60eed60efg60f0d60f3x60f6h60f9r60fax6101c6108y6109y\
610fy611ay611fg6124f6127k613fy6148c614ch614es6151s6155m6162m6167h6168k6170w6177k618bb618ez61a8h61beh\
61c2d61c8x61caa61d2l61e6n6208g620aw620cx620ds620er620fx6210c6211w6212j6216h6218z621aq622aj622el6233c\
6234d6237h623ff6240s6241b6247s624bs624dc624ez6251p6252b6253d6254r6258t625bk6263k6266q6267z6269k626bs\
626cy626dn626eb626fc6270r6273b6276f6279p627ce627ez627fc6280j6284c6289j628ab6291y6292s6293z6295t6296d\
6297k6298z629af629bp62a0k62a1l62a2q62a4h62a5b62a8p62abp62act62b1b62b5d62b9m62bcy62bdc62bfm62c2f62c4z\
62c5d62c6c62c7m62c8n62c9l62ccb62cdp62cel62d0g62d2j62d3t62d4b62d6t62d8j62d9z62dbz62dcb62dfn62e2l62e3j\
62e5y62e6l62e7n62e8b62e9z62eck62eds62efz62f1g62f3q62f4s62f7k62fcp62fdz62fes62ffn6301c6302g6307z6309a\
630ek6311t6316w631az631bl631dw631et631fx6320n6321d6323z6324j6325h6328a632an632bc632fz633at633dw6342w\
6345t6346k6349z634cb634dh634es634fn6350j6355b635el635fs6361j6362h6363d6367p636ej6376c6377j637bn6380x\
6382d6387d6388s6389d638cz638ft6390q6392p6396y6398j63a0l63a2t63a3c63a5j63a7k63a8t63a9y63aac63b3l63b7z\
63b8d63bac63c9r63cdz63cfm63d0t63d2c63d6y63e1w63e3c63e9k63eaj63edj63f4y63fdl6400c6401g6402l6405j640fb\
6410c6413c6414s641cs641eg642at642cb642dd643ax643dc6444s6446b6447y6448b644at6454s6458z6467c6469m6478m\
6479m6482l6485j6487p6491c6492s6495s649ez64a4c64a9l64acq64adb64aec64b0z64b5n64bch64c2l64c5s64cdc64ceq\
64d2q64des64e6c6500p6512z6518r652bj652fz6536s6539g653bg653ef653fz6545g6548x654cd654fm6551j6556a6559j\
655bl655db655ec6562g6563s6566d656cj6570s6572q6574z6577f6587w658bz658cb6591b6597d6599l659cx659fz65a1w\
65a4j65a5c65a7f65a9z65add65afs65b0x65b9f65bds65c1p65c5l65cbx65cfz65d7q65e0w65e2j65e5r65e6d65e7j65e8z\
65e9z65ecx65edx65f1h65f6s65f7k65faw6602a6606k660cc660em660fh6613y6614x661fx6620y6625c6627m6628z662dz\
662fs663cz663ex6643h664bj664cs6652s6653x6655y665aw6664w6666h6668c666ep666fj6670x6674q6676j667az667el\
6682z6687x6691s6696n6697a66aem66b4b66d9s66ddp66f0y66f2q66f3y66f4g66f9c66fcm66fez66fft6700z6708y6709y\
670bp670df6714s6717l671bw671dc671fq6728m672aw672bm672cb672dz672fs6731z6734p6735d673aj673dx6740s6742z\
6743q6746g6749s674el674fx6750c6751c6756z675cd675fs6760g6761t6765l6768y676dh676fb6770j677es677fb6781j\
6784g6789w6790x6795z6797l679am679cg679dz67a2s67a3z67aaq67abf67afk67b6j67b7j67c4b67cfb67d0m67d1g67d2q\
67d3r67d4r67dcg67dez67e0n67e5c67ecj67efk67f1z67f3l67f4c67ffs6805z6807b6808z680bd680fl6811s6813s6816q\
6817l6821x682az6837y6838h6839g683cg683dz6842g6843t6845w6846k6848a684cz6850t6851s6853h6854j6863d6865q\
6868j6869z6876t6881l6885m6886b6897g68a2s68a6m68a7w68a8l68ads68aft68b0x68b3s68c0j68c9m68cbq68cdg68d2b\
68d5z68d8j68dap68e0t68ees68f1l68f5k68fag6905y690dz690ez6912j692dt6930y693dc693fc6954x695ac695el6977k\
697cl6982g6986y6994l699cb69a8z69b4l69b7q69d0h69dbj69fdc6a0af6a1fz6a21m6a2ah6a31y6a47q6a59c6a61x6a71c\
6a80t6a84x6aacm6b20q6b21c6b22h6b23x6b27o6b32y6b3aq6b3ek6b47x6b49q6b4cg6b62z6b63z6b64c6b65b6b66w6b67q\
6b6aw6b79d6b7bs6b7cj6b83y6b86d6b89x6b8as6b8bc6b96z6bb4o6bb5d6bb7y6bbfd6bc1h6bc5y6bcbw6bcdm6bcfm6bd2d\
6bd4b6bd5b6bd6b6bd7p6bd9b6bdbm6be1z6bebh6beft6c0fs6c11m6c13m6c14q6c16n6c1bf6c1ff6c22q6c26h6c27y6c28a\
6c2ed6c2fl6c30q6c34s6c38y6c40t6c41z6c42q6c47h6c49h6c50x6c55s6c57h6c5bx6c5dr6c5eg6c5fj6c60c6c61w6c64t\
6c6aw6c70t6c72j6c79x6c7dq6c7ef6c81q6c82y6c83w6c88s6c89c6c8fq6c99s6c9bp6c9fg6ca1m6ca4o6ca5l6ca6l6ca7c\
6caah6cabm6caej6cb3h6cb8f6cb9y6cbbz6cbcz6cbdg6cbez6cbfy6cc4x6cc5q6cc9q6ccab6cccm6cd5f6cdbf6cden6ce1p\
6ce2b6ce3q6ce5n6ce8z6ceal6cf0t6cf3y6cf5b6cfbx6cfcp6cfdz6d01j6d0by6d12s6d17x6d1bl6d1ed6d25j6d2ah6d31e\
6d32z6d3bh6d3cw6d3dq6d3ep6d41l6d45q6d46j6d47j6d4az6d4bc6d4ej6d51h6d53n6d59z6d5aj6d66p6d69h6d6al6d6ef\
6d74y6d77h6d78j6d82t6d85n6d88x6d89s6d8cy6d8ex6d95t6d9bt6d9dl6d9fl6da1w6da3h6da4d6da6r6da7j6da8z6da9s\
6daaf6dafy6db2y6db5h6db8h6dc0d6dc4z6dc6x6dcbl6dcct6dd1s6dd6n6dd8t6de1d6de4y6deby6decc6deeh6df1s6df3c\
6df7h6df9y6dfbt6e05q6e0ay6e0dz6e10j6e14y6e17s6e1dy6e20q6e21d6e23z6e24b6e29w6e2dw6e2fg6e34k6e38y6e3am\
6e43p6e4dt6e56h6e58x6e5bz6e7ew6e7fs6e83k6e85j6e89g6e90y6e9cl6ea2y6eaax6eafs6eb6r6eban6ec1c6ec7d6ecbz\
6ed1h6ed3z6ed4t6edag6edez6ee1m6ee4l6ee5l6ee6l6ee8b6ee9t6ef4d6f02p6f06q6f0fl6f13l6f14y6f20m6f2bm6f31s\
6f33z6f3ey6f4dw6f58p6f5cq6f5el6f66l6f6dt6f6ec6f84c6f88c6f8ep6f9cl6fa1z6fb3a6fc0j6fd2b7011p704cg706bh\
706dm706fd7070h7075l7076z7078j707cz707ez707fc7089l708ac708ey7092c7094q7095k7099z70acj70adt70aep70afj\
70b3b70b8z70b9d70bcl70bdc70c1s70c2l70c3t70c8l70d8h70d9l70dbz70dfy70e4k70e6f70e7s70e9h70ebt70ecj70edr\
70efx70f7w70f9p70fdf7109y710ah7115h7119b711af7126j7130y7136r714ch714ej715es7164m7167z716ez717ds7184x\
718ax718fx7194r7199x719fs71aca71c3r71cel71d5y71e5z7206b722az722cp7231a7235j7236f7237y7238b7239d723ds\
7247p7248b724cp7259y725bn725fm7261m7262l7267m7269w7272s7275q7279t727ax7280x7281l728ad72acq72aff72b6z\
72b9y72c2k72c4d72c8b72d0h72d7g72d9j72den72e0h72e1j72ecd72edx72ees72f0z72f1y72f8l72fcl730el7316c731bm\
731cc7329x732az732bm732ex7334h733eh733fy736dt7384x7387l7389y738bw7396j739bm73a9w73abm73afh73b0x73b2l\
73bbb73cas73cdz73d0f73e0z73edb7403q7405l7406l7409l7410s7422z7433l7434q7435p7436p743cq745ah745er745fs\
7470g7476y7483l74dcg74e2p74e3b74e4r74e6w74eew74f6p74f7c7504z7518g751as751ct751fs7525s7528y7529s752bf\
752db7530t7531y7532j7533s7535d7537n7538d753bh7545c754cj754fw7554p7559l755cx7565l7566q756af7574c7578j\
7586j758fs7591y7597l7599g759aj759fn75a1y75a4b75a5j75aby75aec75aff75b2p75b5c75b9z75bct75bdj75bej75c5b\
75c7z75c8y75c9j75caq75d2y75d4z75d5h75d8d75dbt75dep75e2l75eah75f0t75f4c75f9b7601c761fw7624l7626s7629d\
762ab762bt7634z7638q764ca7663x7678g767bd767db767eb7682z7684d7686j7687h768bg7691a7696w76aep76b1z76bfm\
76c2y76c5z76c6p76c8y76cay76cea76cfz76d0y76d1j76d2h76d4k76d6g76d7d76d8p76dbs76dfm76eem76efd76f2m76f4z\
76f8x76fcp76fed7701s7709m770bk771fz7720m7728z7729x772fm7736k7737j773at773cy7740z7741z775bj7761s7763d\
7766m776bj776cc7779d7784m7785c778ex7792m77a5p77a7q77a9z77aad77acs77b3t77bbz77d7c77dbm77e2s77e3y77e5z\
77e9j77ebj77edd77eea77f3s77fdx77fef77ffk7801m7802s780cq780dk7812p7814y7816z781ay7827z7830p7834p7837s\
7838z783el7840c7845g7852x7855s785dx786bl786cy786eq7877j787cp7889d788cl788da788es7891b7897w7898d789fd\
78a7b78b0p78b1j78b3t78b4c78ben78c1c78c5b78cal78cbc78d0p78d5k78e8m78f7l78fah7901j793as793cl793es7941q\
7948q7956z795dz795es795fs7965x7968p796dj7977d7978h7981j7984l798ff79b9y79bbl79bdq79beh79c0x79c1s79c3t\
79c6g79c9b79cbq79cdz79d1k79d2m79d8m79dfz79e4c79e6q79e7y79e9z79efj79f0c79f8j79fby79fdh7a00x7a0bc7a0ds\
7a0es7a17b7a1az7a20c7a33w7a3bd7a3cj7a3dj7a3fg7a46m7a57s7a74x7a76j7a77q7a7ak7a7fc7a81t7a83q7a84z7a8dq\
7a91y7a92z7a96j7a97c7a98j7a9cc7a9dw7a9fk7aa5k7abfl7acbl7ad6s7ad9z7adej7adfj7ae0z7ae3j7ae5t7aedj7aefd\
7af9z7affg7b06b7b0bs7b11x7b14b7b1bd7b26f7b28b7b2cd7b3aj7b3cl7b49d7b4bj7b4ff7b50k7b51z7b52t7b54d7b56c\
7b5bs7b77k7b79c7b7eq7b80j7b8dg7b94b7b95j7b97s7ba1g7ba9l7badj7bb1x7bc6z7bc7p7bd3l7bd9g7be1c7beel7bf1l\
7bf7p7c07c7c27h7c3fb7c4dj7c73m7c7bl7c7dz7c89f7c92l7c95p7c97c7c98z7c9fs7ca4y7ca5z7caaf7cael7cb1l7cb3j\
7cb9c7cbej7ccah7cd5g7cd6t7cd9c7cdcm7cdfz7ce0k7cefn7cfbx7d0aw7d20s7d22s7d27j7d2bz7d2fl7d6ex7e41f7e82z\
7ea0j7ea2h7ea4x7ea6y7ea7j7eaaj7eabr7eacw7eafc7eb1s7eb2g7eb3n7eb5z7eb6l7eb7f7eb8z7eb9w7ebaf7ebdn7ebfx\
7ec3l7ec4z7ec5s7ec6x7ec7z7ec8z7ecab7ecds7ecey7ecfj7ed1b7ed2r7ed3j7ed5r7ed8h7ed9g7edax7edcl7eddj7edej\
7edft7ee2j7ee3x7ee5s7ee6t7ee7j7ee9j7eeax7eedx7ef0c7ef3s7ef4w7ef5m7ef7b7ef8c7efcz7efdz7effl7f00z7f04j\
7f05m7f06l7f09j7f0ed7f13h7f14d7f15l7f16b7f18y7f1af7f1df7f20c7f28y7f29s7f2es7f34j7f38g7f3aq7f50g7f51w\
7f55h7f57l7f5af7f62b7f69z7f6az7f6ez7f72s7f8ay7f8cq7f8em7f94g7f9al7f9ex7fa1x7fa4q7fb9g7fbdy7fc1w7fc5c\
7fccy7fd4x7fd8q7fdfd7fe0c7ff0h7ff1a7ffbf7ffcy8000y8001l8003k8005z800ce800ds8010n8015g8017h8018y8019b\
802ap8033e8036y8038s803bc803dd803fg8042n804al804bl804cz8054l8058p805aj806ac8083s8084y8086s8087z8089r\
808bl808cj8096x8098z809ad809bg809dg80a0c80a1g80a2z80a4f80a5f80a9j80aaf80aea80afk80b2y80baf80bes80bfz\
80c0z80c1x80c3w80c6d80ccb80cet80d6p80dap80dcs80deb80e1h80efk80f0y80f3g80f6j80f8x80faa80fdn8102z8106c\
8109m810aj810fz8110q8111n8113n8116b811aj812ff8131t8138l813ep8146t814al814by8150f8151f8154q8155w8165x\
816es8170y8179f817ax817bn817et817ft8180b818ab818fg8198b819bt819cm819dx81a8p81b3s81c0t81c2b81c3y81c6y\
81e3c81eaz81edc81f3z81f4z81fbz81fcj8200y8205j8206y820cs820ds8212s8214t821cs821ew821fz822ah822cb8230j\
8231c8235d8236b8237x8239c8247t8258s826fl8270j8272s8273y827ay827ea8282j828by828ds8292m829cw829dz82a5j\
82a6l82acf82adb82afx82b1h82b3f82b9q82bdy82c7w82cdc82cfs82d1y82d4t82d7m82dbk82deb82dfg82e5r82e6k82ebs\
82efb82f1y82f9p8301z8302m8303f8304q8305m830ej8327j8328c832bm832cc8335y8336c8338r8339r8346j8349c8350j\
8352h8354l835aj8361d8363r8364h8367y836by836fy8377h8386p8389l838es83abm83b1l83b2l83b7h83b9y83bdm83c7g\
83caj83ccj83cfh83dcc83e0b83e9p83f1l83f2f8404t840cm840dp840ew841dl8424y8425y8427x8428s843dl8457z845bg\
8461p8463d846bh846cz8471c8475k8482d848bj8499m849cs84b2p84b8z84c4x84c9r84d1s84d6b84ddl84dfj84ecp8511m\
8513m8517z851aw8521c852bn852cs8537q853ca853db8549j854ar8574y857el8584b859bx85aax85afs85c9j85cfc85d0m\
85d5o85e4t85e9f85fbz8611m8638z864eh864fl8650n8651l865ax865ey866bc8671s8679h867ds867ex8680s8681y8682m\
868aw868cb8695c869cy86a4z86c0z86c6q86c7s86cag86cbd86d4h86d9w86dbz86e4g86eem86f0z86f9y86fee8700s8702f\
8712y8715t8717w8718z871cm8721l8747y8749c874ex8757h8774h8776d878dr879fm87bal87f9x8815r8822c8840x8845x\
884cx884dy8854x8857j8859y8861h8863y8865b8868b886bs886cc8870s8877z8881y8884a888bd888dp8892t8896x889cw\
88abb88adx88b1f88c1c88c2l88c5z88d4y88d5y88d9q88e4k88f3s88f4p88f8l88f9g8902g8910h8912b8925r892at8944x\
895fj897fx8981y8986f89c1j89c2g89c4g89c5m89c6s89c8l89c9j89d2j89e3j89e6c8a00y8a79z8a89y8a8at8a93s8b66j\
8b6cp8ba1j8ba2d8ba3f8ba4r8ba5j8ba8t8ba9r8babq8badx8baey8bafx8bb0j8bb2j8bb3h8bb6y8bb8x8bb9e8bbal8bbcs\
8bbdf8bbes8bbff8bc0j8bc1z8bc4p8bc5z8bc6s8bc8z8bc9s8bcaz8bccz8bcdc8bd1y8bd5s8bd7s8bdac8bdbz8bddh8bded\
8be1g8be2x8be3y8be5g8be6x8be7c8bebj8becw8bedy8befw8bf1y8bf2h8bf4s8bf5s8bf7q8bf8z8bfan8bfbd8bfdf8bfek\
8c01s8c03d8c05l8c06z8c08t8c0ay8c0bm8c0dd8c0eh8c10x8c13w8c17c8c1ay8c1cm8c22x8c23y8c24b8c26q8c28j8c29m\
8c2cm8c2dt8c30l8c31p8c34q8c37g8c41h8c46d8c4cw8c61x8c62h8c6ah8c6by8c79b8c7ac8c89h8c8cm8d1db8d1ez8d1ff\
8d21g8d22c8d23z8d24x8d25b8d26z8d27h8d28z8d29f8d2at8d2bp8d2cb8d2dg8d2ez8d2fg8d30e8d31j8d34t8d35g8d37d\
8d38m8d39f8d3ah8d3cz8d3ej8d3fh8d41l8d42l8d43z8d44z8d4as8d4bf8d4cd8d4es8d4fs8d50c8d54p8d56l8d58z8d5az\
8d5bs8d5ez8d60z8d61s8d62y8d63g8d64c8d66s8d6bh8d70z8d74f8d75z8d76g8d77q8d81c8d85c8d8ay8d8bq8d9ft8da3q\
8db3z8db4p8dbez8dc3y8dcbb8dccd8dd1p8dddj8ddfg8de8k8deag8defl8df3t8df5j8dfad8e0ay8e0cc8e0ft8e1ej8e22t\
8e29c8e2az8e44t8e48d8e4bt8e66b8e6cd8e6dc8e72d8e7fc8e81z8e87c8eabs8eacg8eafq8eb2d8ebat8f66c8f67z8f68g\
8f69x8f6cz8f6el8f6fr8f70h8f74z8f7bq8f7dz8f7fj8f83j8f85f8f86l8f88b8f89h8f8ag8f90f8f91j8f93s8f95y8f96x\
8f97z8f99z8f9bx8f9cg8f9ec8f9fb8fa3l8fa8b8fa9b8fabb8fb0c8fb1r8fb9b8fbdl8fbed8fc1q8fc2y8fc4q8fc5x8fc7g\
8fc8m8fcey8fd0y8fd1j8fd4f8fd8h8fd9z8fdbj8fdcy8fddw8fdel8fdfc8fe2t8fead8febp8fedd8ff0s8ff7m8ff8b8ff9j\
8ffdz9000t9001s9002s9003t9006n9009x900ax900ft9010z9012d9014t9017d901at901bg901ds901ec901fs9020z9022f\
902ed9038y903bl903cb903ey9041d9042s9047y904db904fe9053d9057y9063q9065y906dz906ez9075z907fb9080y9091y\
9093d90a2x90a3n90a6b90aax90aey90afh90b1q90b5s90b9z90bbl90c1y90caj90cel90d1z90ddh90e1j90e7y90e8b90edg\
90f4c90f8d90fdd9102e9119b9149y914bq914cz914dp9152j9157x915af915dy915et9163h9165s916al916cc916et9171j\
9175j9176m9177k9178s917fn9187c9189z918bc9192x919am919bq91c7c91c9y91cas91ccl91cdz91cey91cfl91d1j91dcf\
9274j9488z9489d948eq9492f9493d9499g949dd949ec949fz94a0n94a1b94a2g94a5y94a6q94a7j94a8w94a9g94aen94b1q\
94b3q94b5b94bbz94bej94c0y94c1t94c2b94c3l94c5q94c6m94dct94ddl94e1z94e3x94ecg94edm94f0j94f1y94f2c94f6y\
94f8z94fap94fel9500x9501s9504c9505g9508x950bf950cx9510r9511t9517z9519c951am9521x9523l9524c9525z9526j\
9528x952dd952ej952fj9530m9539q953bd9540d9541m9547z954an954dn9550g9551b955cj9563l956dl9570l9576x957fc\
95e8m95eas95edb95eew95efc95f0r95f2x95f4j95f7m95f8z95f9n95fag95fbw95fdm9600f9601g9602h9605y9609y960ey\
9610c9611l9614k961cf961fd962er9632f9633y9634y9635z9636j963bz963fa9640t9644f9645j9646l9647l9648c964bl\
964cm964dj9650x9655s965bb9661d9662y9664c9668y9669x966ap9675l9676t9677x9685y9686l968bs968fs9690y9694g\
9698a9699x969cz96a7s96b6l96ben96c0q96c1y96c4x96c5y96c6j96c7g96ccc96cdy96cfc96d5d96e8y96eax96f6l96f7l\
96f9b96few9700x9704x9707z9709m970dh9713n9716l971cs971ex9732l9738b9739p9752q9756j9759j975bd975ef9760k\
9761m9762m9769g9773j9774x9776b978bx978da9798q97a0j97adb97e6w97e7r97e9h97edj97f3y97f5y97f6s9875y9876d\
9877q9879x987as987bx987dw987eg987fd9881b9882s9884y9885l9886l9887p9888j988aj9890y9891p9893t9896y9897k\
9898t989cy989de98a0d98a4c98a7q98cef98d8p98def98dfs9910c9965j996df996ey996fj9970s9971b9972s9975e9976r\
997aj997cb997fe9981n9985x9986g9988k998bc998fl9992m9996s9999x9a6cm9a6dy9a6et9a6fx9a70c9a71q9a73b9a74l\
9a76s9a79j9a7bz9a7ct9a7ej9a82m9a84j9a86l9a87h9a8bc9a8cy9a8fj9a91q9a97p9a9as9aa1l9aa4z9aa8g9ab8h9ad3s\
9ad8g9b03z9b3cg9b41k9b42h9b44p9b4fw9b54m9c7cy9c81l9c8db9c9cx9ca4l9cb8j9cc3s9cd6b9cdel9e1fn9e21j9e23m\
9e25o9e26y9e2dy9e2fy9e33y9e35t9e3dg9e3fh9e43j9e45e9e4aq9e4fp9e64h9e70y9e7fl9e93l9ea6m9ebbm9ec4h9ecds\
9ecel9ed1h9ed4q9ed8m9f0ed9f13g9f20s9f3bb9f50q9f7fc9f84l9f8bq9f99l9f9ag9f9fg";

fn pinyin_initial(c: char) -> Option<char> {
    let cp = c as u32;
    if !(0x4e00..0xa000).contains(&cp) {
        return None;
    }
    let table = PINYIN_INITIALS.as_bytes();
    let count = table.len() / 5;
    let (mut lo, mut hi) = (0usize, count);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let e = &table[mid * 5..mid * 5 + 5];
        let code = u32::from_str_radix(std::str::from_utf8(&e[..4]).ok()?, 16).ok()?;
        match cp.cmp(&code) {
            std::cmp::Ordering::Less => hi = mid,
            std::cmp::Ordering::Greater => lo = mid + 1,
            std::cmp::Ordering::Equal => return Some(e[4] as char),
        }
    }
    None
}

fn wildcard_match(pattern: &[char], text: &[char]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (usize::MAX, 0usize);
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star_p = p;
            p += 1;
            star_t = t;
        } else if star_p != usize::MAX {
            p = star_p + 1;
            star_t += 1;
            t = star_t;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

fn initials_of(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if let Some(i) = pinyin_initial(c) {
            out.push(i);
        }
    }
    out
}

fn fuzzy_score(name_low: &str, q: &str) -> i32 {
    let name: Vec<char> = name_low.chars().collect();
    let query: Vec<char> = q.chars().collect();
    let (mut ni, mut first, mut last) = (0usize, -1i64, -1i64);
    for qc in &query {
        let mut found = false;
        while ni < name.len() {
            if name[ni] == *qc {
                if first < 0 {
                    first = ni as i64;
                }
                last = ni as i64;
                ni += 1;
                found = true;
                break;
            }
            ni += 1;
        }
        if !found {
            return 0;
        }
    }
    let gaps = (last - first + 1) - query.len() as i64;
    (100 - gaps as i32 * 2).max(10)
}

/// Shared matcher: score of `name` against an already lower-cased
/// query (0 = no match). Mirrors MatchScore in win11startmenu.cpp.
pub fn match_score(name: &str, query_low: &str) -> i32 {
    if name.is_empty() || query_low.is_empty() {
        return 0;
    }
    let name_low = name.to_lowercase();
    if query_low.contains('*') || query_low.contains('?') {
        let p: Vec<char> = query_low.chars().collect();
        let t: Vec<char> = name_low.chars().collect();
        return if wildcard_match(&p, &t) { 400 } else { 0 };
    }
    let mut best = 0;
    if name_low.starts_with(query_low) {
        best = 300;
    } else if let Some(pos) = name_low.find(query_low) {
        // Hit-position ranking (PocketNT design reference,
        // GPL-3.0): earlier substring hits rank first.
        let pos_chars = name_low[..pos].chars().count();
        best = 200 - pos_chars.min(19) as i32;
    }
    if query_low.chars().all(|c| c.is_ascii_alphanumeric()) {
        let initials = initials_of(name);
        if initials.starts_with(query_low) {
            best = best.max(180);
        } else if let Some(pos) = initials.find(query_low) {
            best = best.max(150 - pos.min(19) as i32);
        }
    }
    if best == 0 {
        best = fuzzy_score(&name_low, query_low);
    }
    best
}

/// One recursive-search hit.
pub struct FileHit {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub score: i32,
}

const SEARCH_CAP: usize = 300;
const SEARCH_DIR_CAP: usize = 30000;
const SEARCH_MAX_DEPTH: usize = 14;

fn skip_dir_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("$RECYCLE.BIN")
        || name.eq_ignore_ascii_case("System Volume Information")
        || name.eq_ignore_ascii_case("Recovery")
}

/// Parallel recursive file search under `root`: worker threads
/// share a directory queue (newest work first is unnecessary -
/// plain FIFO with an active counter), symlinks/junctions are
/// matched by name but never descended, and the walk stops at
/// `cap` hits, SEARCH_DIR_CAP directories, or cancellation.
/// Results are sorted by score, then name. Mirrors the C++
/// WalkWorker traversal in win11startmenu.cpp.
pub fn search_files_parallel(
    root: &str,
    query: &str,
    cap: usize,
    cancel: &std::sync::atomic::AtomicBool,
) -> Vec<FileHit> {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;
    let query_low = query.to_lowercase();
    let queue: Mutex<(VecDeque<(std::path::PathBuf, usize)>, usize)> =
        Mutex::new((VecDeque::from([(std::path::PathBuf::from(root), 0usize)]), 0));
    let results: Mutex<Vec<FileHit>> = Mutex::new(Vec::new());
    let dirs_seen = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 4);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let queue = &queue;
            let results = &results;
            let dirs_seen = &dirs_seen;
            let query_low = &query_low;
            scope.spawn(move || loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let item = {
                    let mut q = queue.lock().unwrap();
                    match q.0.pop_front() {
                        Some(it) => {
                            q.1 += 1;
                            Some(it)
                        }
                        None => None,
                    }
                };
                let Some((dir, depth)) = item else {
                    let active = queue.lock().unwrap().1;
                    if active == 0 {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    continue;
                };
                if let Ok(entries) = std::fs::read_dir(&dir) {
                    for entry in entries.flatten() {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let name = entry.file_name().to_string_lossy().into_owned();
                        let ft = entry.file_type().ok();
                        let is_dir = ft.map(|f| f.is_dir()).unwrap_or(false);
                        let is_link = ft.map(|f| f.is_symlink()).unwrap_or(false);
                        let score = match_score(&name, query_low);
                        if score > 0 {
                            let mut r = results.lock().unwrap();
                            if r.len() < cap {
                                r.push(FileHit {
                                    name: name.clone(),
                                    path: entry.path().to_string_lossy().into_owned(),
                                    is_dir,
                                    score,
                                });
                            }
                            if r.len() >= cap {
                                cancel.store(true, Ordering::Relaxed);
                            }
                        }
                        if is_dir && !is_link && depth < SEARCH_MAX_DEPTH && !skip_dir_name(&name) {
                            if dirs_seen.fetch_add(1, Ordering::Relaxed) < SEARCH_DIR_CAP {
                                queue.lock().unwrap().0.push_back((entry.path(), depth + 1));
                            }
                        }
                    }
                }
                queue.lock().unwrap().1 -= 1;
            });
        }
    });
    let mut hits = results.into_inner().unwrap();
    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.name.chars().count().cmp(&b.name.chars().count())).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    hits
}

// Recursive-lane cache: (root, query) -> set of folders (lower-
// cased full paths) that contain at least one match below them.
struct RecursiveEntry {
    folders_with_matches: std::collections::HashSet<String>,
    done: bool,
}

static SEARCH_CACHE: std::sync::LazyLock<
    std::sync::Mutex<
        std::collections::HashMap<(String, String), std::sync::Arc<std::sync::Mutex<RecursiveEntry>>>,
    >,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
static SEARCH_CANCEL: std::sync::Mutex<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>> =
    std::sync::Mutex::new(None);

fn ensure_recursive_search(
    hwnd: isize,
    root: &str,
    query: &str,
) -> std::sync::Arc<std::sync::Mutex<RecursiveEntry>> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let key = (root.to_lowercase(), query.to_lowercase());
    {
        let cache = SEARCH_CACHE.lock().unwrap();
        if let Some(e) = cache.get(&key) {
            return e.clone();
        }
    }
    // A new (root, query) cancels the previous traversal.
    let cancel = std::sync::Arc::new(AtomicBool::new(false));
    {
        let mut cur = SEARCH_CANCEL.lock().unwrap();
        if let Some(old) = cur.replace(cancel.clone()) {
            old.store(true, Ordering::Relaxed);
        }
    }
    let entry = std::sync::Arc::new(std::sync::Mutex::new(RecursiveEntry {
        folders_with_matches: std::collections::HashSet::new(),
        done: false,
    }));
    {
        let mut cache = SEARCH_CACHE.lock().unwrap();
        if cache.len() >= 8 {
            cache.clear();
        }
        cache.insert(key, entry.clone());
    }
    let root_owned = root.to_string();
    let query_owned = query.to_string();
    let entry2 = entry.clone();
    std::thread::spawn(move || {
        let hits = search_files_parallel(&root_owned, &query_owned, SEARCH_CAP, &cancel);
        let root_low = root_owned.to_lowercase();
        let mut folders = std::collections::HashSet::new();
        for hit in &hits {
            // every ancestor below the root (and the hit folder
            // itself when the hit is a directory) contains a match
            let mut p = if hit.is_dir {
                hit.path.clone()
            } else {
                std::path::Path::new(&hit.path)
                    .parent()
                    .map(|x| x.to_string_lossy().into_owned())
                    .unwrap_or_default()
            };
            loop {
                let low = p.to_lowercase();
                if low.len() <= root_low.len() {
                    break;
                }
                folders.insert(low);
                match std::path::Path::new(&p).parent() {
                    Some(parent) => p = parent.to_string_lossy().into_owned(),
                    None => break,
                }
            }
        }
        log(&format!("filesearch done root={root_owned} q={query_owned} hits={} folders={}", hits.len(), folders.len()));
        {
            let mut e = entry2.lock().unwrap();
            e.folders_with_matches = folders;
            e.done = true;
        }
        // Re-enumerate so IncludeObject can prune folders that
        // contain no match (same refresh route as the watcher).
        unsafe {
            PostMessageW(hwnd as HWND, crate::WM_FE_SHELLNOTIFY, 0, SHCNE_UPDATEDIR as isize);
        }
    });
    entry
}

fn absolute_item_path(s: &State, child: *const WITEMIDLIST) -> String {
    unsafe {
        let Some(parent) = &s.pidl else { return String::new() };
        let abs = ILCombine(parent.as_ptr(), child as *mut ITEMIDLIST);
        if abs.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 1024];
        let ok = SHGetPathFromIDListW(abs, buf.as_mut_ptr());
        ILFree(abs);
        if ok == 0 {
            return String::new();
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        String::from_utf16_lossy(&buf[..len])
    }
}

impl ICommDlgBrowser_Impl for Browser_Impl {
    fn OnDefaultCommand(&self, ppshv: Ref<IShellView>) -> Result<()> {
        let s = self.st();
        let Some(view) = ppshv.as_ref() else { return Err(notimpl()) };
        let Ok(fv) = view.cast::<IFolderView2>() else { return Err(notimpl()) };
        let mut handled = false;
        unsafe {
            if let Ok(items) = fv.Items::<windows::Win32::UI::Shell::IShellItemArray>(windows::Win32::UI::Shell::SVGIO_SELECTION) {
                if let Ok(count) = items.GetCount() {
                    for i in 0..count {
                        let Ok(item) = items.GetItemAt(i) else { continue };
                        let mut abs: *mut ITEMIDLIST = null_mut();
                        if SHGetIDListFromObject(item.as_raw(), &mut abs) != 0 || abs.is_null() {
                            continue;
                        }
                        let Some(p) = Pidl::from_raw(abs) else { continue };
                        // v0.7.8: one token-free chain for folders
                        // and files (crate::open_pidl) — no
                        // GetAttributes, no ShellExecuteEx primary
                        // route (ERROR_NO_TOKEN in PE).
                        log(&format!("OnDefaultCommand item={i} known={}", p.known_clsid().unwrap_or("-")));
                        crate::open_pidl(s, p, crate::OpenMode::Default);
                        handled = true;
                    }
                }
            }
        }
        if handled { Ok(()) } else { Err(notimpl()) }
    }
    fn OnStateChange(&self, _ppshv: Ref<IShellView>, uchange: u32) -> Result<()> {
        if uchange == CDBOSC_SELCHANGE || uchange == CDBOSC_RENAME {
            // A bulk selection can signal once per row. The consumer reads
            // the current selection, so only one notification is needed.
            let s = self.st();
            let hwnd = s.hwnd;
            commands::post_once(&mut s.selection_pending, || unsafe { PostMessageW(hwnd, WM_FE_SELCHANGED, 0, 0) != 0 });
        }
        Ok(())
    }
    fn IncludeObject(&self, _ppshv: Ref<IShellView>, pidl: *const WITEMIDLIST) -> Result<()> {
        // Search filtering runs through IncludeObject (the documented
        // ICommDlgBrowser hook DefView honours during enumeration);
        // IFolderFilterSite is not guaranteed on a bare DefView.
        // v0.7.8: the shared matcher (substring / pinyin-initial /
        // fuzzy / wildcard) decides by name; folders additionally
        // stay visible while the parallel recursive lane proves
        // they contain a match below them (optimistic until the
        // traversal finishes, then a refresh prunes).
        let s = self.st();
        if s.search_text.is_empty() || pidl.is_null() {
            return Ok(());
        }
        let Some(folder) = &s.folder else { return Ok(()) };
        let name = commands::display_name(folder, pidl);
        let query_low = s.search_text.to_lowercase();
        if match_score(&name, &query_low) > 0 {
            return Ok(());
        }
        // The display name hides extensions when the shell is set
        // that way; wildcard queries ("*.txt") must still match,
        // so the parsing name (real file name) gets a vote too.
        let real = commands::parsing_name(folder, pidl);
        if !real.is_empty() && real != name && match_score(&real, &query_low) > 0 {
            return Ok(());
        }
        // Folder test without GetAttributesOf (v0.7.8: synchronous
        // shell attribute queries on drive items can block on
        // volume probing): combine to an absolute PIDL and use
        // the CLSID/path heuristic.
        let is_folder = unsafe {
            match &s.pidl {
                Some(cur) => Pidl::from_raw(ILCombine(cur.as_ptr(), pidl as *mut ITEMIDLIST)).map(|abs| abs.is_folder_like()).unwrap_or(false),
                None => false,
            }
        };
        if is_folder {
            let root = s.pidl.as_ref().map(|p| p.file_path()).unwrap_or_default();
            if !root.is_empty() {
                let entry = ensure_recursive_search(s.hwnd as isize, &root, &s.search_text);
                let e = entry.lock().unwrap();
                if !e.done {
                    return Ok(()); // optimistic until the traversal lands
                }
                let item_path = absolute_item_path(s, pidl).to_lowercase();
                if !item_path.is_empty() && e.folders_with_matches.contains(&item_path) {
                    return Ok(());
                }
            }
        }
        Err(Error::from_hresult(windows::Win32::Foundation::S_FALSE))
    }
}

impl IServiceProvider_Impl for Browser_Impl {
    fn QueryService(&self, _guidservice: *const GUID, riid: *const GUID, ppvobject: *mut *mut c_void) -> Result<()> {
        // Mirror the base IShellBrowserImpl::QueryService: answer by
        // riid for the interfaces this browser implements (DefView
        // asks for the top-level browser through here).
        unsafe {
            if ppvobject.is_null() {
                return Err(Error::from_hresult(E_POINTER));
            }
            *ppvobject = null_mut();
            let Some(browser) = self.st().browser.clone() else {
                return Err(Error::from_hresult(E_NOINTERFACE));
            };
            let riid = *riid;
            if riid == windows::core::IUnknown::IID {
                *ppvobject = browser.cast::<windows::core::IUnknown>()?.into_raw();
            } else if riid == IOleWindow::IID {
                *ppvobject = browser.cast::<IOleWindow>()?.into_raw();
            } else if riid == IShellBrowser::IID {
                *ppvobject = browser.into_raw();
            } else if riid == ICommDlgBrowser::IID {
                *ppvobject = browser.cast::<ICommDlgBrowser>()?.into_raw();
            } else if riid == IServiceProvider::IID {
                *ppvobject = browser.cast::<IServiceProvider>()?.into_raw();
            } else if riid == IOleCommandTarget::IID {
                *ppvobject = browser.cast::<IOleCommandTarget>()?.into_raw();
            } else {
                return Err(Error::from_hresult(E_NOINTERFACE));
            }
            Ok(())
        }
    }
}

impl IOleCommandTarget_Impl for Browser_Impl {
    fn QueryStatus(&self, _pguidcmdgroup: *const GUID, _ccmds: u32, _prgcmds: *mut OLECMD, _pcmdtext: *mut OLECMDTEXT) -> Result<()> {
        Err(Error::from_hresult(E_FAIL))
    }
    fn Exec(&self, _pguidcmdgroup: *const GUID, _ncmdid: u32, _ncmdexecopt: u32, _pvain: *const VARIANT, _pvaout: *mut VARIANT) -> Result<()> {
        Err(Error::from_hresult(E_FAIL))
    }
}

// ---------------------------------------------------------------------------
// navigation
// ---------------------------------------------------------------------------
pub fn open_new_window(pidl: &Pidl) {
    // Token-free CreateProcess through the shared desktop launch
    // helper (v0.7.8); known namespace targets are named in the
    // log by their CLSID recognition.
    let known = pidl.known_clsid().unwrap_or("-");
    let ok = winrust_common::desktop::launch_explorer_pidl_hex(&pidl.to_hex());
    log(&format!("open_new_window known={known} ok={}", ok as u8));
}

pub fn go_back(s: &mut State) -> i32 {
    let Some(target) = s.back.pop() else { return 1 };
    if let Some(cur) = s.pidl.take() {
        s.forward.push(cur);
    }
    navigate_inner(s, target, false)
}

pub fn go_forward(s: &mut State) -> i32 {
    let Some(target) = s.forward.pop() else { return 1 };
    if let Some(cur) = s.pidl.take() {
        s.back.push(cur);
    }
    navigate_inner(s, target, false)
}

pub fn go_up(s: &mut State) -> i32 {
    let Some(cur) = &s.pidl else { return -1 };
    unsafe {
        let parent = ILClone(cur.as_ptr());
        if parent.is_null() || ILRemoveLastID(parent) == 0 {
            if !parent.is_null() { ILFree(parent); }
            return -1;
        }
        match Pidl::from_raw(parent) {
            Some(p) => navigate(s, p, true),
            None => -1,
        }
    }
}

pub fn navigate(s: &mut State, target: Pidl, push_history: bool) -> i32 {
    if push_history {
        if let Some(cur) = s.pidl.take() {
            s.back.push(cur);
        }
        s.forward.clear();
    }
    navigate_inner(s, target, push_history)
}

fn navigate_inner(s: &mut State, target: Pidl, _push_history: bool) -> i32 {
    log(&format!("navigate start known={} path='{}'", target.known_clsid().unwrap_or("-"), target.file_path()));
    unsafe {
        // bind the folder
        let folder: IShellFolder = if target.size() <= 2 {
            match SHGetDesktopFolder() {
                Ok(f) => f,
                Err(e) => return e.code().0,
            }
        } else {
            let desktop = match SHGetDesktopFolder() {
                Ok(f) => f,
                Err(e) => return e.code().0,
            };
            match desktop.BindToObject::<_, IShellFolder>(target.as_ptr() as *const WITEMIDLIST, None) {
                Ok(f) => f,
                Err(e) => {
                    log(&format!("BindToObject failed hr=0x{:08X}", e.code().0 as u32));
                    return e.code().0;
                }
            }
        };
        if s.browser.is_none() {
            let b: IShellBrowser = Browser { state: s as *mut State }.into();
            s.browser = Some(b);
        }
        let browser = s.browser.clone().unwrap();
        let view: IShellView = match folder.CreateViewObject(WHWND(s.hwnd as *mut c_void)) {
            Ok(v) => v,
            Err(e) => {
                log(&format!("CreateViewObject failed hr=0x{:08X}", e.code().0 as u32));
                return e.code().0;
            }
        };
        // v0.7.8: no synchronous diagnostic enumeration here. The
        // old EnumObjects walk ran on the UI thread before the
        // view existed; for This PC it enumerated (and probed)
        // every drive inline, stalling the first navigation past
        // the core's ready-event budget. DefView enumerates
        // into the view itself; the item count is logged after
        // UIActivate below.
        let is_pc = target.is_my_computer();
        let fs = FOLDERSETTINGS {
            ViewMode: if is_pc { 6 } else { s.view_mode as u32 }, // FVM_TILE / stored mode
            fFlags: 0x0020_2001, // FWF_FULLROWSELECT | FWF_SHOWSELALWAYS | FWF_AUTOARRANGE (base flags + full-row)
        };
        let vr = chrome::view_rect(s);
        let wrect = windows::Win32::Foundation::RECT { left: vr.left, top: vr.top, right: vr.right, bottom: vr.bottom };
        let prev = s.view.clone();
        // CreateViewWindow can enumerate synchronously. Don't filter the
        // destination with the previous folder's query, even on the first pass.
        let previous_query = std::mem::take(&mut s.search_text);
        let view_hwnd = match view.CreateViewWindow(prev.as_ref(), &fs, &browser, &wrect) {
            Ok(h) => h,
            Err(e) => {
                s.search_text = previous_query;
                log(&format!("CreateViewWindow hr=0x{:08X}", e.code().0 as u32));
                return e.code().0;
            }
        };
        log("CreateViewWindow hr=0x00000000");
        let _ = view.UIActivate(SVUIA_ACTIVATE_FOCUS.0 as u32);
        // Signal ready as soon as the first view window exists.
        // The old signal point (after the whole first navigation
        // plus notify/watcher/status tail in run()) let a slow
        // This PC drive enumeration blow the core's ready budget
        // (503). A first-navigation failure before this point
        // still exits without signalling; the core then logs
        // explorer-failed and opens nothing (no classic fallback).
        s.signal_ready();
        if let Ok(fv) = view.cast::<IFolderView2>() {
            let n = fv.ItemCount(windows::Win32::UI::Shell::SVGIO_ALLVIEW).unwrap_or(-1);
            log(&format!("after UIActivate itemcount={n}"));
        }
        // retire the previous view
        if let Some(old) = s.view.take() {
            let _ = old.DestroyViewWindow();
        }
        unregister_notify(s);
        s.view = Some(view);
        s.view_hwnd = view_hwnd.0 as HWND;
        s.folder = Some(folder);
        s.pidl = Some(target);
        KillTimer(s.hwnd, commands::TIMER_SEARCH);
        s.label_edit_active = false;
        commands::clear_search(s);
        ShowWindow(s.view_hwnd, SW_SHOW);
        log(&format!("view visible={} lv visible={}", IsWindowVisible(s.view_hwnd), IsWindowVisible(s.h_listview)));
        chrome::attach_listview(s);
        log(&format!("after attach lv visible={}", IsWindowVisible(s.h_listview)));
        if !s.h_listview.is_null() {
            let n = SendMessageW(s.h_listview, 0x1004, 0, 0); // LVM_GETITEMCOUNT
            log(&format!("listview itemcount={n}"));
        } else {
            log("listview not found");
        }
        commands::apply_view_mode(s);
        // 503: always pin the sort (default name ascending), not
        // only a user-chosen one. Without an explicit sort column
        // DefView presents items in raw enumeration order, so a
        // refresh of a large folder visibly reshuffled rows.
        commands::set_sort(s, s.sort_field, s.sort_asc, false);
        s.pidl_hex = s.pidl.as_ref().map(|p| p.to_hex()).unwrap_or_default();
        s.refresh_gen = s.refresh_gen.wrapping_add(1);
        cancel_pending_refresh(s);
        register_notify(s);
        start_watcher(s);
        commands::update_title(s);
        commands::rebuild_crumbs(s);
        commands::sync_nav_selection(s);
        commands::update_command_states(s);
        commands::update_status(s);
        chrome::layout(s);
        s.invalidate();
        s.status_tries = 0;
        let tr = SetTimer(s.hwnd, 77, 200, None);
        log(&format!("SetTimer77 ret={tr}"));
        log(&format!("NAVIGATE OK {}", s.title));
        0
    }
}

pub fn destroy_view(s: &mut State) {
    commands::flush_view_settings(s);
    cancel_pending_refresh(s);
    unregister_notify(s);
    if let Some(v) = s.view.take() {
        unsafe {
            let _ = v.UIActivate(0); // SVUIA_DEACTIVATE
            let _ = v.DestroyViewWindow();
        }
    }
    s.view_hwnd = null_mut();
    s.h_listview = null_mut();
    s.folder = None;
    s.browser = None;
}

// ---------------------------------------------------------------------------
// shell change notifications
// ---------------------------------------------------------------------------
/// Structural item events worth a view refresh (create/delete/
/// rename/mkdir/rmdir/update). Content-write notifications are
/// deliberately excluded (see start_watcher).
const ITEM_EVENTS: i32 = (SHCNE_RENAMEFOLDER | SHCNE_RENAMEITEM | SHCNE_MKDIR | SHCNE_RMDIR
    | SHCNE_CREATE | SHCNE_DELETE | SHCNE_UPDATEITEM | SHCNE_UPDATEDIR) as i32;
/// Quiet period before a coalesced refresh runs, and the cap on
/// how long a continuous stream of changes can defer it.
const REFRESH_DEBOUNCE_MS: u64 = 350;
const REFRESH_MAX_WAIT_MS: u64 = 1500;
const TIMER_REFRESH: usize = 78;

/// Delay for the next coalesced refresh given how long the first
/// pending change has already waited.
fn refresh_delay_ms(waited_ms: u64) -> u64 {
    REFRESH_DEBOUNCE_MS.min(REFRESH_MAX_WAIT_MS.saturating_sub(waited_ms))
}

pub fn cancel_pending_refresh(s: &mut State) {
    s.refresh_pending_since = None;
    s.refresh_coalesced = 0;
    unsafe { KillTimer(s.hwnd, TIMER_REFRESH) };
}

/// Queue one deferred Refresh for a burst of change events.
/// Design reference only (async/debounced enumeration in modern
/// file managers); implementation is ours.
fn schedule_refresh(s: &mut State) {
    let now = std::time::Instant::now();
    let since = *s.refresh_pending_since.get_or_insert(now);
    s.refresh_coalesced = s.refresh_coalesced.saturating_add(1);
    let delay = refresh_delay_ms(now.duration_since(since).as_millis() as u64);
    unsafe { SetTimer(s.hwnd, TIMER_REFRESH, delay.max(1) as u32, None) };
}

/// Timer 78: run the single coalesced Refresh. Redraw is frozen
/// across the re-enumeration and the pinned sort is re-applied
/// before the one repaint, so rows never present in raw
/// enumeration order mid-refresh.
pub fn on_refresh_timer(s: &mut State) {
    unsafe { KillTimer(s.hwnd, TIMER_REFRESH) };
    if s.refresh_pending_since.take().is_none() {
        return;
    }
    let coalesced = std::mem::take(&mut s.refresh_coalesced);
    unsafe {
        if crate::label_editing(s) {
            // Never cancel a label edit; retry after the quiet period.
            s.refresh_pending_since = Some(std::time::Instant::now());
            s.refresh_coalesced = coalesced;
            SetTimer(s.hwnd, TIMER_REFRESH, REFRESH_DEBOUNCE_MS as u32, None);
            return;
        }
        let t0 = std::time::Instant::now();
        if !s.h_listview.is_null() {
            SendMessageW(s.h_listview, WM_SETREDRAW, 0, 0);
        }
        if let Some(v) = &s.view {
            let _ = v.Refresh();
        }
        commands::set_sort(s, s.sort_field, s.sort_asc, false);
        s.refresh_gen = s.refresh_gen.wrapping_add(1);
        chrome::apply_listview_colors(s);
        if !s.h_listview.is_null() {
            SendMessageW(s.h_listview, WM_SETREDRAW, 1, 0);
            windows_sys::Win32::Graphics::Gdi::InvalidateRect(s.h_listview, null_mut(), 0);
        }
        commands::update_status(s);
        commands::update_command_states(s);
        s.invalidate();
        // One log line per executed refresh (never per event: the
        // log file may live in the watched folder).
        log(&format!(
            "refresh coalesced={coalesced} ms={} gen={}",
            t0.elapsed().as_millis(),
            s.refresh_gen
        ));
    }
}

pub fn register_notify(s: &mut State) {
    unregister_notify(s);
    unsafe {
        if let Some(p) = &s.pidl {
            // 503: non-recursive, structural events only. The old
            // recursive ALLEVENTS registration reported every
            // change anywhere under e.g. System32, and the handler
            // answered each with a full synchronous Refresh of the
            // current folder -- rows flickered/reshuffled and the
            // UI thread never drained its queue.
            let entry = SHChangeNotifyEntry { pidl: p.as_ptr(), fRecursive: 0 };
            s.notify_reg = SHChangeNotifyRegister(
                s.hwnd,
                SHCNRF_ShellLevel | SHCNRF_NewDelivery | SHCNRF_InterruptLevel,
                ITEM_EVENTS,
                crate::WM_FE_SHELLNOTIFY,
                1,
                &entry,
            );
            let err = windows_sys::Win32::Foundation::GetLastError();
            log(&format!("notify register folder reg={} err={err} iswindow={}", s.notify_reg, IsWindow(s.hwnd)));
            if s.notify_reg == 0 {
                // Fall back to old-style delivery (no NewDelivery): the
                // event code arrives in lParam, pidls in wParam.
                s.notify_reg = SHChangeNotifyRegister(
                    s.hwnd,
                    SHCNRF_ShellLevel | SHCNRF_InterruptLevel,
                    ITEM_EVENTS,
                    crate::WM_FE_SHELLNOTIFY,
                    1,
                    &entry,
                );
                let err2 = windows_sys::Win32::Foundation::GetLastError();
                log(&format!("notify register folder fallback reg={} err={err2}", s.notify_reg));
            }
        }
        let mut desk: *mut ITEMIDLIST = null_mut();
        if SHGetSpecialFolderLocation(null_mut(), CSIDL_DESKTOP as i32, &mut desk) == 0 && !desk.is_null() {
            let entry = SHChangeNotifyEntry { pidl: desk, fRecursive: 0 };
            s.notify_reg_drives = SHChangeNotifyRegister(
                s.hwnd,
                SHCNRF_ShellLevel | SHCNRF_NewDelivery | SHCNRF_InterruptLevel,
                (SHCNE_DRIVEADD as i32 | SHCNE_DRIVEREMOVED as i32 | SHCNE_MEDIAINSERTED as i32 | SHCNE_MEDIAREMOVED as i32),
                crate::WM_FE_SHELLNOTIFY,
                1,
                &entry,
            );
            ILFree(desk);
        }
    }
}

pub fn unregister_notify(s: &mut State) {
    unsafe {
        if s.notify_reg != 0 {
            SHChangeNotifyDeregister(s.notify_reg);
            s.notify_reg = 0;
        }
        if s.notify_reg_drives != 0 {
            SHChangeNotifyDeregister(s.notify_reg_drives);
            s.notify_reg_drives = 0;
        }
    }
    stop_watcher(s);
}

// ---------------------------------------------------------------------------
// directory watcher (ReadDirectoryChangesW)
//
// SHChangeNotifyRegister returned 0 in CI (both NewDelivery and
// old-style), and DefView's rename label stayed stale without shell
// notifications. Our own watcher guarantees item freshness: any change
// in the current folder posts WM_FE_SHELLNOTIFY (event in lParam,
// old-style) and on_shell_notify refreshes the view. kernel32 only,
// so it also works in the minimal PE.
// ---------------------------------------------------------------------------
pub fn stop_watcher(s: &mut State) {
    if let Some(stop) = s.watch_stop.take() {
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

pub fn start_watcher(s: &mut State) {
    stop_watcher(s);
    let Some(p) = &s.pidl else { return };
    let dir = p.file_path();
    if dir.is_empty() || !std::path::Path::new(&dir).is_dir() {
        return;
    }
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    s.watch_stop = Some(stop.clone());
    let hwnd_bits = s.hwnd as usize;
    std::thread::spawn(move || unsafe {
        use windows_sys::Win32::Storage::FileSystem::*;
        use windows_sys::Win32::System::IO::{CancelIoEx, OVERLAPPED};
        use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
        let wide_dir: Vec<u16> = dir.encode_utf16().chain(std::iter::once(0)).collect();
        let hdir = CreateFileW(
            wide_dir.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            null_mut(),
        );
        if hdir == INVALID_HANDLE_VALUE || hdir.is_null() {
            log(&format!("watcher CreateFile failed dir={dir}"));
            return;
        }
        let ev = CreateEventW(null_mut(), 1, 0, null_mut());
        if ev.is_null() {
            CloseHandle(hdir);
            return;
        }
        log(&format!("watcher started dir={dir}"));
        let mut buf = vec![0u8; 8192];
        // 503: structural changes only. LAST_WRITE/SIZE/CREATION
        // fired for every append to a log file in the opened
        // folder (and for our own %TEMP% log when it lived there),
        // each one triggering a full Refresh -- opening the logs
        // folder froze the window and starved the shell. Content
        // writes do not change the listing; size/date columns
        // refresh on the next structural change or manual F5.
        let filter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME;
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let mut ov: OVERLAPPED = std::mem::zeroed();
            ov.hEvent = ev;
            let mut bytes: u32 = 0;
            let ok = ReadDirectoryChangesW(hdir, buf.as_mut_ptr() as *mut _, buf.len() as u32, 0, filter, &mut bytes, &mut ov, None);
            if ok == 0 {
                break;
            }
            // Wait in slices so the stop flag is honored promptly.
            let mut signaled = false;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let w = WaitForSingleObject(ev, 400);
                if w == 0 {
                    signaled = true;
                    break;
                }
            }
            if signaled {
                PostMessageW(hwnd_bits as HWND, crate::WM_FE_SHELLNOTIFY, 0, SHCNE_UPDATEDIR as isize);
            }
        }
        CancelIoEx(hdir, null_mut());
        CloseHandle(ev);
        CloseHandle(hdir);
        log("watcher stopped");
    });
}

pub fn on_shell_notify(s: &mut State, wp: windows_sys::Win32::Foundation::WPARAM, lp: windows_sys::Win32::Foundation::LPARAM) {
    unsafe {
        let mut event: i32 = 0;
        let lock = if wp == 0 { null_mut() } else {
            SHChangeNotification_Lock(wp as HANDLE, lp as u32, null_mut(), &mut event)
        };
        if !lock.is_null() {
            SHChangeNotification_Unlock(lock);
        } else {
            // Old-style delivery: lParam carries the event code.
            event = lp as i32;
        }
        // No per-event log write (503): events can arrive in a
        // storm, and the log file itself may be in this folder.
        let drive_events = (SHCNE_DRIVEADD as i32 | SHCNE_DRIVEREMOVED as i32 | SHCNE_MEDIAINSERTED as i32 | SHCNE_MEDIAREMOVED as i32);
        if event & drive_events != 0 {
            commands::invalidate_nav_drives(s);
            commands::rebuild_nav(s);
            chrome::layout(s);
            commands::update_status(s);
            commands::update_command_states(s);
            s.invalidate();
        }
        // Item-level changes: coalesce into one deferred Refresh
        // (timer 78) instead of re-enumerating synchronously per
        // event on the UI thread.
        if event & ITEM_EVENTS != 0 {
            schedule_refresh(s);
        }
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::{refresh_delay_ms, REFRESH_DEBOUNCE_MS, REFRESH_MAX_WAIT_MS};

    #[test]
    fn debounce_quiet_period_then_cap() {
        assert_eq!(refresh_delay_ms(0), REFRESH_DEBOUNCE_MS);
        assert_eq!(refresh_delay_ms(1000), REFRESH_DEBOUNCE_MS);
        // Near the cap the remaining wait shrinks so a continuous
        // stream cannot defer the refresh forever.
        assert_eq!(refresh_delay_ms(REFRESH_MAX_WAIT_MS - 100), 100);
        assert_eq!(refresh_delay_ms(REFRESH_MAX_WAIT_MS), 0);
        assert_eq!(refresh_delay_ms(REFRESH_MAX_WAIT_MS + 5000), 0);
    }
}
