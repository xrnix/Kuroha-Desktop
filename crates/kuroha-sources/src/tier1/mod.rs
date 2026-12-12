pub mod ahrigallery;
pub mod asurascans;
pub mod atsumaru;
pub mod batoto;
pub mod cinblue;
pub mod comicfury;
pub mod comiciviewer;
pub mod comicomoe;
pub mod comix;
pub mod dbmultiverse;
pub mod duckscans;
pub mod fsicomics;
pub mod galleryadults;
pub mod gigaviewer;
pub mod globalcomix;
pub mod guya;
pub mod heancms;
pub mod hentai3;
pub mod hentaihand;
pub mod hentairun;
pub mod html_cms;
pub mod keyoapp;
pub mod kemono;
pub mod leagueoflegends;
pub mod madara;
pub mod madtheme;
pub mod mangaball;
pub mod mangadex;
pub mod mangadot;
pub mod mangafire;
pub mod mangalotus;
pub mod mangamillion;
pub mod mangapill;
pub mod mangaplus;
pub mod mangapluscreators;
pub mod mangaswat;
pub mod mangathemesia;
pub mod mangatown;
pub mod manhwa18net;
pub mod masonry;
pub mod myreadingmanga;
pub mod namicomi;
pub mod niadd;
pub mod ninehentai;
pub mod pizzareader;
pub mod plumics;
pub mod pornpics;
pub mod rawspa;
pub mod rokuhentai;
pub mod servers;
pub mod sexkomix2;
pub mod simplyhentai;
pub mod sinmh;
pub mod solomanga;
pub mod swarm;
pub mod tapas;
pub mod tcbscans;
pub mod thelibraryofohara;
pub mod toomics;
pub mod toonspace;
pub mod toonsutra;
pub mod webcomics;
pub mod webtoons;
pub mod xcomic;
pub mod yaoime;
pub mod zeistmanga;
pub mod zinmangaart;

use crate::error::Result;
use crate::http::HttpClient;
use crate::model::{Chapter, CmsEngine, Manga, Page, SearchFilters, SourceConfig};

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    match cfg.engine.unwrap_or(CmsEngine::Madara) {
        CmsEngine::Madara => madara::popular(http, cfg, page).await,
        CmsEngine::MangaThemesia => mangathemesia::popular(http, cfg, page).await,
        CmsEngine::MangaDexApi => mangadex::popular(http, cfg, page).await,
        CmsEngine::HeanCms | CmsEngine::Iken => heancms::popular(http, cfg, page).await,
        CmsEngine::Guya => guya::popular(http, cfg, page).await,
        CmsEngine::ZeistManga => zeistmanga::popular(http, cfg, page).await,
        CmsEngine::PizzaReader => pizzareader::popular(http, cfg, page).await,
        CmsEngine::Keyoapp => keyoapp::popular(http, cfg, page).await,
        CmsEngine::Madtheme => madtheme::popular(http, cfg, page).await,
        CmsEngine::MangaBall => mangaball::popular(http, cfg, page).await,
        CmsEngine::MangaDot => mangadot::popular(http, cfg, page).await,
        CmsEngine::LeagueOfLegends => leagueoflegends::popular(http, cfg, page).await,
        CmsEngine::HentaiRun => hentairun::popular(http, cfg, page).await,
        CmsEngine::ComicFury => comicfury::popular(http, cfg, page).await,
        CmsEngine::ComiciViewer => comiciviewer::popular(http, cfg, page).await,
        CmsEngine::TheLibraryOfOhara => thelibraryofohara::popular(http, cfg, page).await,
        CmsEngine::Hentai3 => hentai3::popular(http, cfg, page).await,
        CmsEngine::HentaiHand => hentaihand::popular(http, cfg, page).await,
        CmsEngine::MangaMillion => mangamillion::popular(http, cfg, page).await,
        CmsEngine::GlobalComix => globalcomix::popular(http, cfg, page).await,
        CmsEngine::NamiComi => namicomi::popular(http, cfg, page).await,
        CmsEngine::MangaPlus => mangaplus::popular(http, cfg, page).await,
        CmsEngine::MangaFire => mangafire::popular(http, cfg, page).await,
        CmsEngine::CinBlue => cinblue::popular(http, cfg, page).await,
        CmsEngine::Plumics => plumics::popular(http, cfg, page).await,
        CmsEngine::Xcomic => xcomic::popular(http, cfg, page).await,
        CmsEngine::ToonSpace => toonspace::popular(http, cfg, page).await,
        CmsEngine::PornPics => pornpics::popular(http, cfg, page).await,
        CmsEngine::Swarm => swarm::popular(http, cfg, page).await,
        CmsEngine::SexKomix2 => sexkomix2::popular(http, cfg, page).await,
        CmsEngine::Webcomics => webcomics::popular(http, cfg, page).await,
        CmsEngine::FsiComics => fsicomics::popular(http, cfg, page).await,
        CmsEngine::Niadd => niadd::popular(http, cfg, page).await,
        CmsEngine::MangaLotus => mangalotus::popular(http, cfg, page).await,
        CmsEngine::MyReadingManga => myreadingmanga::popular(http, cfg, page).await,
        CmsEngine::Webtoons => webtoons::popular(http, cfg, page).await,
        CmsEngine::Toomics => toomics::popular(http, cfg, page).await,
        CmsEngine::AhriGallery => ahrigallery::popular(http, cfg, page).await,
        CmsEngine::GalleryAdults => galleryadults::popular(http, cfg, page).await,
        CmsEngine::Yaoime => yaoime::popular(http, cfg, page).await,
        CmsEngine::SinMh => sinmh::popular(http, cfg, page).await,
        CmsEngine::GigaViewer => gigaviewer::popular(http, cfg, page).await,
        CmsEngine::SimplyHentai => simplyhentai::popular(http, cfg, page).await,
        CmsEngine::ComicoMoe => comicomoe::popular(http, cfg, page).await,
        CmsEngine::Toonsutra => toonsutra::popular(http, cfg, page).await,
        CmsEngine::AsuraScans => asurascans::popular(http, cfg, page).await,
        CmsEngine::Batoto => batoto::popular(http, cfg, page).await,
        CmsEngine::Manhwa18Net => manhwa18net::popular(http, cfg, page).await,
        CmsEngine::MangaPlusCreators => mangapluscreators::popular(http, cfg, page).await,
        CmsEngine::ZinMangaArt => zinmangaart::popular(http, cfg, page).await,
        CmsEngine::Masonry => masonry::popular(http, cfg, page).await,
        CmsEngine::RawSpa => rawspa::popular(http, cfg, page).await,
        CmsEngine::DuckScans => duckscans::popular(http, cfg, page).await,
        CmsEngine::Atsumaru => atsumaru::popular(http, cfg, page).await,
        CmsEngine::RokuHentai => rokuhentai::popular(http, cfg, page).await,
        CmsEngine::Kemono => kemono::popular(http, cfg, page).await,
        CmsEngine::SoloManga => solomanga::popular(http, cfg, page).await,
        CmsEngine::DbMultiverse => dbmultiverse::popular(http, cfg, page).await,
        CmsEngine::MangaPill => mangapill::popular(http, cfg, page).await,
        CmsEngine::TcbScans => tcbscans::popular(http, cfg, page).await,
        CmsEngine::NineHentai => ninehentai::popular(http, cfg, page).await,
        CmsEngine::Mangatown => mangatown::popular(http, cfg, page).await,
        CmsEngine::Tapas => tapas::popular(http, cfg, page).await,
        CmsEngine::Comix => comix::popular(http, cfg, page).await,
        CmsEngine::MangaSwat => mangaswat::popular(http, cfg, page).await,
        CmsEngine::Komga => servers::popular(http, cfg, page, false).await,
        CmsEngine::Kavita => servers::popular(http, cfg, page, true).await,
        other => html_cms::popular(http, cfg, other, page).await,
    }
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    match cfg.engine.unwrap_or(CmsEngine::Madara) {
        CmsEngine::Madara => madara::search(http, cfg, query, page, filters).await,
        CmsEngine::MangaThemesia => mangathemesia::search(http, cfg, query, page, filters).await,
        CmsEngine::MangaDexApi => mangadex::search(http, cfg, query, page, filters).await,
        CmsEngine::HeanCms | CmsEngine::Iken => heancms::search(http, cfg, query, page, filters).await,
        CmsEngine::Guya => guya::search(http, cfg, query, page).await,
        CmsEngine::ZeistManga => zeistmanga::search(http, cfg, query, page).await,
        CmsEngine::PizzaReader => pizzareader::search(http, cfg, query, page).await,
        CmsEngine::Keyoapp => keyoapp::search(http, cfg, query, page, filters).await,
        CmsEngine::Madtheme => madtheme::search(http, cfg, query, page, filters).await,
        CmsEngine::MangaBall => mangaball::search(http, cfg, query, page, filters).await,
        CmsEngine::MangaDot => mangadot::search(http, cfg, query, page, filters).await,
        CmsEngine::LeagueOfLegends => leagueoflegends::search(http, cfg, query, page, filters).await,
        CmsEngine::HentaiRun => hentairun::search(http, cfg, query, page, filters).await,
        CmsEngine::ComicFury => comicfury::search(http, cfg, query, page, filters).await,
        CmsEngine::ComiciViewer => comiciviewer::search(http, cfg, query, page).await,
        CmsEngine::TheLibraryOfOhara => thelibraryofohara::search(http, cfg, query, page, filters).await,
        CmsEngine::Hentai3 => hentai3::search(http, cfg, query, page).await,
        CmsEngine::MangaMillion => mangamillion::search(http, cfg, query, page, filters).await,
        CmsEngine::GlobalComix => globalcomix::search(http, cfg, query, page, filters).await,
        CmsEngine::NamiComi => namicomi::search(http, cfg, query, page, filters).await,
        CmsEngine::MangaPlus => mangaplus::search(http, cfg, query, page, filters).await,
        CmsEngine::MangaFire => mangafire::search(http, cfg, query, page, filters).await,
        CmsEngine::CinBlue => cinblue::search(http, cfg, query, page, filters).await,
        CmsEngine::Plumics => plumics::search(http, cfg, query, page, filters).await,
        CmsEngine::Xcomic => xcomic::search(http, cfg, query, page, filters).await,
        CmsEngine::ToonSpace => toonspace::search(http, cfg, query, page, filters).await,
        CmsEngine::MyReadingManga => myreadingmanga::search(http, cfg, query, page, filters).await,
        CmsEngine::Webtoons => webtoons::search(http, cfg, query, page).await,
        CmsEngine::SexKomix2 => sexkomix2::search(http, cfg, query, page, filters).await,
        CmsEngine::Webcomics => webcomics::search(http, cfg, query, page, filters).await,
        CmsEngine::FsiComics => fsicomics::search(http, cfg, query, page, filters).await,
        CmsEngine::Niadd => niadd::search(http, cfg, query, page, filters).await,
        CmsEngine::MangaLotus => mangalotus::search(http, cfg, query, page, filters).await,
        CmsEngine::Yaoime => yaoime::search(http, cfg, query, page, filters).await,
        CmsEngine::SinMh => sinmh::search(http, cfg, query, page).await,
        CmsEngine::GigaViewer => gigaviewer::search(http, cfg, query, page).await,
        CmsEngine::SimplyHentai => simplyhentai::search(http, cfg, query, page).await,
        CmsEngine::ComicoMoe => comicomoe::search(http, cfg, query, page).await,
        CmsEngine::Toonsutra => toonsutra::search(http, cfg, query, page).await,
        CmsEngine::AsuraScans => asurascans::search(http, cfg, query, page).await,
        CmsEngine::Batoto => batoto::search(http, cfg, query, page, filters).await,
        CmsEngine::Manhwa18Net => manhwa18net::search(http, cfg, query, page).await,
        CmsEngine::MangaPlusCreators => mangapluscreators::search(http, cfg, query, page).await,
        CmsEngine::ZinMangaArt => zinmangaart::search(http, cfg, query, page).await,
        CmsEngine::Masonry => masonry::search(http, cfg, query, page).await,
        CmsEngine::RawSpa => rawspa::search(http, cfg, query, page).await,
        CmsEngine::DuckScans => duckscans::search(http, cfg, query, page).await,
        CmsEngine::Atsumaru => atsumaru::search(http, cfg, query, page).await,
        CmsEngine::RokuHentai => rokuhentai::search(http, cfg, query, page).await,
        CmsEngine::Kemono => kemono::search(http, cfg, query, page).await,
        CmsEngine::SoloManga => solomanga::search(http, cfg, query, page).await,
        CmsEngine::DbMultiverse => dbmultiverse::search(http, cfg, query, page).await,
        CmsEngine::MangaPill => mangapill::search(http, cfg, query, page).await,
        CmsEngine::TcbScans => tcbscans::search(http, cfg, query, page).await,
        CmsEngine::NineHentai => ninehentai::search(http, cfg, query, page).await,
        CmsEngine::Mangatown => mangatown::search(http, cfg, query, page).await,
        CmsEngine::Tapas => tapas::search(http, cfg, query, page).await,
        CmsEngine::Comix => comix::search(http, cfg, query, page, filters).await,
        CmsEngine::MangaSwat => mangaswat::search(http, cfg, query, page, filters).await,
        CmsEngine::Komga => servers::search(http, cfg, query, page, filters, false).await,
        CmsEngine::Kavita => servers::search(http, cfg, query, page, filters, true).await,
        other => html_cms::search(http, cfg, other, query, page).await,
    }
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    match cfg.engine.unwrap_or(CmsEngine::Madara) {
        CmsEngine::Madara => madara::details(http, cfg, url).await,
        CmsEngine::MangaThemesia => mangathemesia::details(http, cfg, url).await,
        CmsEngine::MangaDexApi => mangadex::details(http, cfg, url).await,
        CmsEngine::HeanCms | CmsEngine::Iken => heancms::details(http, cfg, url).await,
        CmsEngine::Guya => guya::details(http, cfg, url).await,
        CmsEngine::ZeistManga => zeistmanga::details(http, cfg, url).await,
        CmsEngine::PizzaReader => pizzareader::details(http, cfg, url).await,
        CmsEngine::Keyoapp => keyoapp::details(http, cfg, url).await,
        CmsEngine::Madtheme => madtheme::details(http, cfg, url).await,
        CmsEngine::MangaBall => mangaball::details(http, cfg, url).await,
        CmsEngine::MangaDot => mangadot::details(http, cfg, url).await,
        CmsEngine::LeagueOfLegends => leagueoflegends::details(http, cfg, url).await,
        CmsEngine::HentaiRun => hentairun::details(http, cfg, url).await,
        CmsEngine::ComicFury => comicfury::details(http, cfg, url).await,
        CmsEngine::ComiciViewer => comiciviewer::details(http, cfg, url).await,
        CmsEngine::TheLibraryOfOhara => thelibraryofohara::details(http, cfg, url).await,
        CmsEngine::Hentai3 => hentai3::details(http, cfg, url).await,
        CmsEngine::HentaiHand => hentaihand::details(http, cfg, url).await,
        CmsEngine::MangaMillion => mangamillion::details(http, cfg, url).await,
        CmsEngine::GlobalComix => globalcomix::details(http, cfg, url).await,
        CmsEngine::NamiComi => namicomi::details(http, cfg, url).await,
        CmsEngine::MangaPlus => mangaplus::details(http, cfg, url).await,
        CmsEngine::MangaFire => mangafire::details(http, cfg, url).await,
        CmsEngine::CinBlue => cinblue::details(http, cfg, url).await,
        CmsEngine::Plumics => plumics::details(http, cfg, url).await,
        CmsEngine::Xcomic => xcomic::details(http, cfg, url).await,
        CmsEngine::ToonSpace => toonspace::details(http, cfg, url).await,
        CmsEngine::PornPics => pornpics::details(http, cfg, url).await,
        CmsEngine::Swarm => swarm::details(http, cfg, url).await,
        CmsEngine::SexKomix2 => sexkomix2::details(http, cfg, url).await,
        CmsEngine::Webcomics => webcomics::details(http, cfg, url).await,
        CmsEngine::FsiComics => fsicomics::details(http, cfg, url).await,
        CmsEngine::Niadd => niadd::details(http, cfg, url).await,
        CmsEngine::MangaLotus => mangalotus::details(http, cfg, url).await,
        CmsEngine::MyReadingManga => myreadingmanga::details(http, cfg, url).await,
        CmsEngine::Webtoons => webtoons::details(http, cfg, url).await,
        CmsEngine::Toomics => toomics::details(http, cfg, url).await,
        CmsEngine::AhriGallery => ahrigallery::details(http, cfg, url).await,
        CmsEngine::GalleryAdults => galleryadults::details(http, cfg, url).await,
        CmsEngine::Yaoime => yaoime::details(http, cfg, url).await,
        CmsEngine::SinMh => sinmh::details(http, cfg, url).await,
        CmsEngine::GigaViewer => gigaviewer::details(http, cfg, url).await,
        CmsEngine::SimplyHentai => simplyhentai::details(http, cfg, url).await,
        CmsEngine::ComicoMoe => comicomoe::details(http, cfg, url).await,
        CmsEngine::Toonsutra => toonsutra::details(http, cfg, url).await,
        CmsEngine::AsuraScans => asurascans::details(http, cfg, url).await,
        CmsEngine::Batoto => batoto::details(http, cfg, url).await,
        CmsEngine::Manhwa18Net => manhwa18net::details(http, cfg, url).await,
        CmsEngine::MangaPlusCreators => mangapluscreators::details(http, cfg, url).await,
        CmsEngine::ZinMangaArt => zinmangaart::details(http, cfg, url).await,
        CmsEngine::Masonry => masonry::details(http, cfg, url).await,
        CmsEngine::RawSpa => rawspa::details(http, cfg, url).await,
        CmsEngine::DuckScans => duckscans::details(http, cfg, url).await,
        CmsEngine::Atsumaru => atsumaru::details(http, cfg, url).await,
        CmsEngine::RokuHentai => rokuhentai::details(http, cfg, url).await,
        CmsEngine::Kemono => kemono::details(http, cfg, url).await,
        CmsEngine::SoloManga => solomanga::details(http, cfg, url).await,
        CmsEngine::DbMultiverse => dbmultiverse::details(http, cfg, url).await,
        CmsEngine::MangaPill => mangapill::details(http, cfg, url).await,
        CmsEngine::TcbScans => tcbscans::details(http, cfg, url).await,
        CmsEngine::NineHentai => ninehentai::details(http, cfg, url).await,
        CmsEngine::Mangatown => mangatown::details(http, cfg, url).await,
        CmsEngine::Tapas => tapas::details(http, cfg, url).await,
        CmsEngine::Comix => comix::details(http, cfg, url).await,
        CmsEngine::MangaSwat => mangaswat::details(http, cfg, url).await,
        CmsEngine::Komga => servers::details(http, cfg, url, false).await,
        CmsEngine::Kavita => servers::details(http, cfg, url, true).await,
        other => html_cms::details(http, cfg, other, url).await,
    }
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    match cfg.engine.unwrap_or(CmsEngine::Madara) {
        CmsEngine::Madara => madara::chapters(http, cfg, url).await,
        CmsEngine::MangaThemesia => mangathemesia::chapters(http, cfg, url).await,
        CmsEngine::MangaDexApi => mangadex::chapters(http, cfg, url).await,
        CmsEngine::HeanCms | CmsEngine::Iken => heancms::chapters(http, cfg, url).await,
        CmsEngine::Guya => guya::chapters(http, cfg, url).await,
        CmsEngine::ZeistManga => zeistmanga::chapters(http, cfg, url).await,
        CmsEngine::PizzaReader => pizzareader::chapters(http, cfg, url).await,
        CmsEngine::Keyoapp => keyoapp::chapters(http, cfg, url).await,
        CmsEngine::Madtheme => madtheme::chapters(http, cfg, url).await,
        CmsEngine::MangaBall => mangaball::chapters(http, cfg, url).await,
        CmsEngine::MangaDot => mangadot::chapters(http, cfg, url).await,
        CmsEngine::LeagueOfLegends => leagueoflegends::chapters(http, cfg, url).await,
        CmsEngine::HentaiRun => hentairun::chapters(http, cfg, url).await,
        CmsEngine::ComicFury => comicfury::chapters(http, cfg, url).await,
        CmsEngine::ComiciViewer => comiciviewer::chapters(http, cfg, url).await,
        CmsEngine::TheLibraryOfOhara => thelibraryofohara::chapters(http, cfg, url).await,
        CmsEngine::Hentai3 => hentai3::chapters(http, cfg, url).await,
        CmsEngine::HentaiHand => hentaihand::chapters(http, cfg, url).await,
        CmsEngine::MangaMillion => mangamillion::chapters(http, cfg, url).await,
        CmsEngine::GlobalComix => globalcomix::chapters(http, cfg, url).await,
        CmsEngine::NamiComi => namicomi::chapters(http, cfg, url).await,
        CmsEngine::MangaPlus => mangaplus::chapters(http, cfg, url).await,
        CmsEngine::MangaFire => mangafire::chapters(http, cfg, url).await,
        CmsEngine::CinBlue => cinblue::chapters(http, cfg, url).await,
        CmsEngine::Plumics => plumics::chapters(http, cfg, url).await,
        CmsEngine::Xcomic => xcomic::chapters(http, cfg, url).await,
        CmsEngine::ToonSpace => toonspace::chapters(http, cfg, url).await,
        CmsEngine::PornPics => pornpics::chapters(http, cfg, url).await,
        CmsEngine::Swarm => swarm::chapters(http, cfg, url).await,
        CmsEngine::SexKomix2 => sexkomix2::chapters(http, cfg, url).await,
        CmsEngine::Webcomics => webcomics::chapters(http, cfg, url).await,
        CmsEngine::FsiComics => fsicomics::chapters(http, cfg, url).await,
        CmsEngine::Niadd => niadd::chapters(http, cfg, url).await,
        CmsEngine::MangaLotus => mangalotus::chapters(http, cfg, url).await,
        CmsEngine::MyReadingManga => myreadingmanga::chapters(http, cfg, url).await,
        CmsEngine::Webtoons => webtoons::chapters(http, cfg, url).await,
        CmsEngine::Toomics => toomics::chapters(http, cfg, url).await,
        CmsEngine::AhriGallery => ahrigallery::chapters(http, cfg, url).await,
        CmsEngine::GalleryAdults => galleryadults::chapters(http, cfg, url).await,
        CmsEngine::Yaoime => yaoime::chapters(http, cfg, url).await,
        CmsEngine::SinMh => sinmh::chapters(http, cfg, url).await,
        CmsEngine::GigaViewer => gigaviewer::chapters(http, cfg, url).await,
        CmsEngine::SimplyHentai => simplyhentai::chapters(http, cfg, url).await,
        CmsEngine::ComicoMoe => comicomoe::chapters(http, cfg, url).await,
        CmsEngine::Toonsutra => toonsutra::chapters(http, cfg, url).await,
        CmsEngine::AsuraScans => asurascans::chapters(http, cfg, url).await,
        CmsEngine::Batoto => batoto::chapters(http, cfg, url).await,
        CmsEngine::Manhwa18Net => manhwa18net::chapters(http, cfg, url).await,
        CmsEngine::MangaPlusCreators => mangapluscreators::chapters(http, cfg, url).await,
        CmsEngine::ZinMangaArt => zinmangaart::chapters(http, cfg, url).await,
        CmsEngine::Masonry => masonry::chapters(http, cfg, url).await,
        CmsEngine::RawSpa => rawspa::chapters(http, cfg, url).await,
        CmsEngine::DuckScans => duckscans::chapters(http, cfg, url).await,
        CmsEngine::Atsumaru => atsumaru::chapters(http, cfg, url).await,
        CmsEngine::RokuHentai => rokuhentai::chapters(http, cfg, url).await,
        CmsEngine::Kemono => kemono::chapters(http, cfg, url).await,
        CmsEngine::SoloManga => solomanga::chapters(http, cfg, url).await,
        CmsEngine::DbMultiverse => dbmultiverse::chapters(http, cfg, url).await,
        CmsEngine::MangaPill => mangapill::chapters(http, cfg, url).await,
        CmsEngine::TcbScans => tcbscans::chapters(http, cfg, url).await,
        CmsEngine::NineHentai => ninehentai::chapters(http, cfg, url).await,
        CmsEngine::Mangatown => mangatown::chapters(http, cfg, url).await,
        CmsEngine::Tapas => tapas::chapters(http, cfg, url).await,
        CmsEngine::Comix => comix::chapters(http, cfg, url).await,
        CmsEngine::MangaSwat => mangaswat::chapters(http, cfg, url).await,
        CmsEngine::Komga => servers::chapters(http, cfg, url, false).await,
        CmsEngine::Kavita => servers::chapters(http, cfg, url, true).await,
        other => html_cms::chapters(http, cfg, other, url).await,
    }
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    match cfg.engine.unwrap_or(CmsEngine::Madara) {
        CmsEngine::Madara => madara::pages(http, cfg, url).await,
        CmsEngine::MangaThemesia => mangathemesia::pages(http, cfg, url).await,
        CmsEngine::MangaDexApi => mangadex::pages(http, cfg, url).await,
        CmsEngine::HeanCms | CmsEngine::Iken => heancms::pages(http, cfg, url).await,
        CmsEngine::Guya => guya::pages(http, cfg, url).await,
        CmsEngine::ZeistManga => zeistmanga::pages(http, cfg, url).await,
        CmsEngine::PizzaReader => pizzareader::pages(http, cfg, url).await,
        CmsEngine::Keyoapp => keyoapp::pages(http, cfg, url).await,
        CmsEngine::Madtheme => madtheme::pages(http, cfg, url).await,
        CmsEngine::MangaBall => mangaball::pages(http, cfg, url).await,
        CmsEngine::MangaDot => mangadot::pages(http, cfg, url).await,
        CmsEngine::LeagueOfLegends => leagueoflegends::pages(http, cfg, url).await,
        CmsEngine::HentaiRun => hentairun::pages(http, cfg, url).await,
        CmsEngine::ComicFury => comicfury::pages(http, cfg, url).await,
        CmsEngine::ComiciViewer => comiciviewer::pages(http, cfg, url).await,
        CmsEngine::TheLibraryOfOhara => thelibraryofohara::pages(http, cfg, url).await,
        CmsEngine::Hentai3 => hentai3::pages(http, cfg, url).await,
        CmsEngine::HentaiHand => hentaihand::pages(http, cfg, url).await,
        CmsEngine::MangaMillion => mangamillion::pages(http, cfg, url).await,
        CmsEngine::GlobalComix => globalcomix::pages(http, cfg, url).await,
        CmsEngine::NamiComi => namicomi::pages(http, cfg, url).await,
        CmsEngine::MangaPlus => mangaplus::pages(http, cfg, url).await,
        CmsEngine::MangaFire => mangafire::pages(http, cfg, url).await,
        CmsEngine::CinBlue => cinblue::pages(http, cfg, url).await,
        CmsEngine::Plumics => plumics::pages(http, cfg, url).await,
        CmsEngine::Xcomic => xcomic::pages(http, cfg, url).await,
        CmsEngine::ToonSpace => toonspace::pages(http, cfg, url).await,
        CmsEngine::PornPics => pornpics::pages(http, cfg, url).await,
        CmsEngine::Swarm => swarm::pages(http, cfg, url).await,
        CmsEngine::SexKomix2 => sexkomix2::pages(http, cfg, url).await,
        CmsEngine::Webcomics => webcomics::pages(http, cfg, url).await,
        CmsEngine::FsiComics => fsicomics::pages(http, cfg, url).await,
        CmsEngine::Niadd => niadd::pages(http, cfg, url).await,
        CmsEngine::MangaLotus => mangalotus::pages(http, cfg, url).await,
        CmsEngine::MyReadingManga => myreadingmanga::pages(http, cfg, url).await,
        CmsEngine::Webtoons => webtoons::pages(http, cfg, url).await,
        CmsEngine::Toomics => toomics::pages(http, cfg, url).await,
        CmsEngine::AhriGallery => ahrigallery::pages(http, cfg, url).await,
        CmsEngine::GalleryAdults => galleryadults::pages(http, cfg, url).await,
        CmsEngine::Yaoime => yaoime::pages(http, cfg, url).await,
        CmsEngine::SinMh => sinmh::pages(http, cfg, url).await,
        CmsEngine::GigaViewer => gigaviewer::pages(http, cfg, url).await,
        CmsEngine::SimplyHentai => simplyhentai::pages(http, cfg, url).await,
        CmsEngine::ComicoMoe => comicomoe::pages(http, cfg, url).await,
        CmsEngine::Toonsutra => toonsutra::pages(http, cfg, url).await,
        CmsEngine::AsuraScans => asurascans::pages(http, cfg, url).await,
        CmsEngine::Batoto => batoto::pages(http, cfg, url).await,
        CmsEngine::Manhwa18Net => manhwa18net::pages(http, cfg, url).await,
        CmsEngine::MangaPlusCreators => mangapluscreators::pages(http, cfg, url).await,
        CmsEngine::ZinMangaArt => zinmangaart::pages(http, cfg, url).await,
        CmsEngine::Masonry => masonry::pages(http, cfg, url).await,
        CmsEngine::RawSpa => rawspa::pages(http, cfg, url).await,
        CmsEngine::DuckScans => duckscans::pages(http, cfg, url).await,
        CmsEngine::Atsumaru => atsumaru::pages(http, cfg, url).await,
        CmsEngine::RokuHentai => rokuhentai::pages(http, cfg, url).await,
        CmsEngine::Kemono => kemono::pages(http, cfg, url).await,
        CmsEngine::SoloManga => solomanga::pages(http, cfg, url).await,
        CmsEngine::DbMultiverse => dbmultiverse::pages(http, cfg, url).await,
        CmsEngine::MangaPill => mangapill::pages(http, cfg, url).await,
        CmsEngine::TcbScans => tcbscans::pages(http, cfg, url).await,
        CmsEngine::NineHentai => ninehentai::pages(http, cfg, url).await,
        CmsEngine::Mangatown => mangatown::pages(http, cfg, url).await,
        CmsEngine::Tapas => tapas::pages(http, cfg, url).await,
        CmsEngine::Comix => comix::pages(http, cfg, url).await,
        CmsEngine::MangaSwat => mangaswat::pages(http, cfg, url).await,
        CmsEngine::Komga => servers::pages(http, cfg, url, false).await,
        CmsEngine::Kavita => servers::pages(http, cfg, url, true).await,
        other => html_cms::pages(http, cfg, other, url).await,
    }
}
