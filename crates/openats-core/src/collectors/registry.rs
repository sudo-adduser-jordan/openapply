use crate::collectors::Collector;
use crate::models::AtsType;

pub fn get_collector(ats: AtsType) -> Option<Box<dyn Collector>> {
    match ats {
        AtsType::Amazon => Some(crate::collectors::amazon::create()),
        AtsType::Apple => Some(crate::collectors::apple::create()),
        AtsType::Arbetsformedlingen => Some(crate::collectors::arbetsformedlingen::create()),
        AtsType::Ashby => Some(crate::collectors::ashby::create()),
        AtsType::Avature => Some(crate::collectors::avature::create()),
        AtsType::Bamboohr => Some(crate::collectors::bamboohr::create()),
        AtsType::Breezy => Some(crate::collectors::breezy::create()),
        AtsType::Builtin => Some(crate::collectors::builtin::create()),
        AtsType::Bundesagentur => Some(crate::collectors::bundesagentur::create()),
        AtsType::Cornerstone => Some(crate::collectors::cornerstone::create()),
        AtsType::Eightfold => Some(crate::collectors::eightfold::create()),
        AtsType::Eures => Some(crate::collectors::eures::create()),
        AtsType::Gem => Some(crate::collectors::gem::create()),
        AtsType::Getonbrd => Some(crate::collectors::getonbrd::create()),
        AtsType::Google => Some(crate::collectors::google::create()),
        AtsType::Greenhouse => Some(crate::collectors::greenhouse::create()),
        AtsType::Icims => Some(crate::collectors::icims::create()),
        AtsType::InfojobsEs => Some(crate::collectors::infojobs_es::create()),
        AtsType::Jazzhr => Some(crate::collectors::jazzhr::create()),
        AtsType::JobsCz => Some(crate::collectors::jobs_cz::create()),
        AtsType::Jobsch => Some(crate::collectors::jobsch::create()),
        AtsType::JoinCom => Some(crate::collectors::join_com::create()),
        AtsType::Lever => Some(crate::collectors::lever::create()),
        AtsType::Manfred => Some(crate::collectors::manfred::create()),
        AtsType::Mercor => Some(crate::collectors::mercor::create()),
        AtsType::Meta => Some(crate::collectors::meta::create()),
        AtsType::Oracle => Some(crate::collectors::oracle::create()),
        AtsType::Personio => Some(crate::collectors::personio::create()),
        AtsType::Phenom => Some(crate::collectors::phenom::create()),
        AtsType::Pinpoint => Some(crate::collectors::pinpoint::create()),
        AtsType::Programathor => Some(crate::collectors::programathor::create()),
        AtsType::Recruitee => Some(crate::collectors::recruitee::create()),
        AtsType::Recruiterbox => Some(crate::collectors::recruiterbox::create()),
        AtsType::Remoteok => Some(crate::collectors::remoteok::create()),
        AtsType::Rippling => Some(crate::collectors::rippling::create()),
        AtsType::Smartrecruiters => Some(crate::collectors::smartrecruiters::create()),
        AtsType::Successfactors => Some(crate::collectors::successfactors::create()),
        AtsType::Taleo => Some(crate::collectors::taleo::create()),
        AtsType::Teamtailor => Some(crate::collectors::teamtailor::create()),
        AtsType::Jobscore => Some(crate::collectors::jobscore::create()),
        AtsType::Comeet => Some(crate::collectors::comeet::create()),
        AtsType::Recruiterflow => Some(crate::collectors::recruiterflow::create()),
        AtsType::Homerun => Some(crate::collectors::homerun::create()),
        AtsType::Hiringthing => Some(crate::collectors::hiringthing::create()),
        AtsType::Paylocity => Some(crate::collectors::paylocity::create()),
        AtsType::Tesla => Some(crate::collectors::tesla::create()),
        AtsType::Thehub => Some(crate::collectors::thehub::create()),
        AtsType::Tiktok => Some(crate::collectors::tiktok::create()),
        AtsType::Uber => Some(crate::collectors::uber::create()),
        AtsType::Usajobs => Some(crate::collectors::usajobs::create()),
        AtsType::Wanted => Some(crate::collectors::wanted::create()),
        AtsType::Welcometothejungle => Some(crate::collectors::welcometothejungle::create()),
        AtsType::Wellfound => Some(crate::collectors::wellfound::create()),
        AtsType::Weworkremotely => Some(crate::collectors::weworkremotely::create()),
        AtsType::Workable => Some(crate::collectors::workable::create()),
        AtsType::Workday => Some(crate::collectors::workday::create()),
        AtsType::Ycombinator => Some(crate::collectors::ycombinator::create()),
        AtsType::Custom => None,
    }
}

pub fn registered_ats() -> Vec<AtsType> {
    AtsType::ALL
        .iter()
        .copied()
        .filter(|ats| get_collector(*ats).is_some())
        .collect()
}

pub fn all_collectors() -> Vec<Box<dyn Collector>> {
    AtsType::ALL
        .iter()
        .filter_map(|ats| get_collector(*ats))
        .collect()
}
